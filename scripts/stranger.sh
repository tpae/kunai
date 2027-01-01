#!/usr/bin/env bash
# Can an IPFS node that has never heard of kunai fetch a pin? On a network of
# its own, with no way out: kunai's Kubo configured by deploy/kubo-init, a
# third node that is the whole DHT, the block store behind an HTTPS address
# with no kunai server in the path, and a stock Kubo that is told the pin's
# name and nothing else. It resolves the name, fetches every block of the
# version and checks each against its hash; kunai's Kubo sends none and
# stores none. A repository with branches is there too: only its tips are
# announced, and the stranger walks from them to every older version.
# With KUNAI_STRANGER_PACKS=on small blocks share files (docs/architecture.md, "Packs"), and
# the HTTPS address asks kunai-server for what the store does not have under
# its own name, as rule 5 of the CDN rule says.
#   scripts/stranger.sh [<image of the stranger>...]
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
NODE=${KUNAI_KUBO_IMAGE:-ipfs/kubo:v0.41.0}
STRANGERS=("$@")
[ $# -gt 0 ] || STRANGERS=(ipfs/kubo:v0.41.0 ipfs/kubo:v0.43.2)
P=${KUNAI_STRANGER_PREFIX:-kunai-stranger}
RPC=${KUNAI_STRANGER_RPC_PORT:-5029} PORT=${KUNAI_STRANGER_PORT:-8099} OPERATOR=127.0.0.1:${KUNAI_STRANGER_OPERATOR_PORT:-8199}
PACKS=${KUNAI_STRANGER_PACKS:-off} HOST=127.0.0.1
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
# Docker for Mac shares /private/var, which mktemp calls /var.
WORK=$(cd "$WORK" && pwd -P)
SERVER=
cleanup() {
  [ -z "$SERVER" ] || { kill "$SERVER"; wait "$SERVER"; } 2>/dev/null || true
  docker rm -fv "$P-node" "$P-dht" "$P-web" "$P-b" >/dev/null 2>&1 || true
  docker network rm "$P" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT
cleanup; mkdir -p "$WORK/init" "$WORK/data/store"
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; docker logs "$P-b" 2>&1 | tail -15 || true; exit 1; }
ipfs() { local c=$1; shift; docker exec -u ipfs "$P-$c" ipfs "$@"; }
ip() { docker inspect -f "{{(index .NetworkSettings.Networks \"$P\").IPAddress}}" "$P-$1"; }
up() { # container, peers it must have
  for _ in $(seq 100); do
    # Not before: a command run while the node is set up takes its lock.
    docker logs "$P-$1" 2>&1 | grep -q 'Daemon is ready' || { sleep 0.3; continue; }
    [ "$(ipfs "$1" swarm peers 2>/dev/null | grep -c . || true)" -ge "$2" ] && ipfs "$1" swarm addrs listen >/dev/null 2>&1 && return
    sleep 0.3
  done
  fail "$1 did not come up: $(docker logs "$P-$1" 2>&1 | tail -5)"
}

# A network without the public one: nothing but these nodes.
cat > "$WORK/init/900-test.sh" <<'I'
#!/bin/sh
set -e
ipfs config profile apply test >/dev/null
ipfs config Routing.Type dht
ipfs config --json Addresses.Swarm '["/ip4/0.0.0.0/tcp/4001"]'
ipfs config --json Discovery.MDNS.Enabled false
ipfs bootstrap rm --all >/dev/null
ipfs config --json AutoConf.Enabled false
ipfs config --json DNS.Resolvers '{}'
ipfs config --json Routing.DelegatedRouters '[]'
ipfs config --json Ipns.DelegatedPublishers '[]'
ipfs config --json Swarm.RelayClient.Enabled false
ipfs config --json AutoTLS.Enabled false
[ -z "$DHT" ] || ipfs bootstrap add "$DHT" >/dev/null
[ -z "$RPC_OPEN" ] || ipfs config Addresses.API /ip4/0.0.0.0/tcp/5001
# The test's certificate is its own. The one setting a stranger has changed.
[ -z "$STRANGER" ] || ipfs config --json HTTPRetrieval.TLSInsecureSkipVerify true
I
docker network create --internal "$P" >/dev/null
ASK=
if [ "$PACKS" = on ]; then
  # The server listens where the containers of this network reach the machine.
  HOST=$(docker network inspect -f '{{(index .IPAM.Config 0).Gateway}}' "$P")
  ASK="@none {
			path /ipfs/*
			not file
		}
		reverse_proxy @none $HOST:$PORT"
fi
cat > "$WORK/Caddyfile" <<C
{
	auto_https disable_redirects
	log {
		format json
	}
}
https://blocks.kunai.test {
	tls internal
	log
	@blocks path /ipfs/* /ipns/*
	handle @blocks {
		root * /store
		$ASK
		header Content-Type application/vnd.ipld.raw
		file_server
	}
	respond 404
}
C
docker run -d --name "$P-dht" --network "$P" -v "$WORK/init:/container-init.d:ro" -e DHT= -e RPC_OPEN= -e STRANGER= "$NODE" >/dev/null
docker run -d --name "$P-web" --network "$P" --network-alias blocks.kunai.test \
  -v "$WORK/data/store:/store:ro" -v "$WORK/Caddyfile:/etc/caddy/Caddyfile:ro" caddy:2 >/dev/null
up dht 0
DHT=/ip4/$(ip dht)/tcp/4001/p2p/$(ipfs dht id -f '<id>')
# kunai-server runs on this machine, so this node also has a port here.
cp deploy/kubo-init/001-kunai.sh "$WORK/init/"
docker create --name "$P-node" -p "127.0.0.1:$RPC:5001" -v "$WORK/init:/container-init.d:ro" \
  -e DHT="$DHT" -e RPC_OPEN=1 -e STRANGER= -e KUNAI_BLOCK_URL=https://blocks.kunai.test "$NODE" >/dev/null
docker network connect "$P" "$P-node"
docker start "$P-node" >/dev/null
up node 1
[ "$(ipfs node config Addresses.AppendAnnounce)" = "[
  \"/dns/blocks.kunai.test/tcp/443/https\"
]" ] || fail "the node does not announce the block address"

export KUNAI_DATA=$WORK/data KUNAI_BIND=$HOST:$PORT KUNAI_OPERATOR_BIND=$OPERATOR KUNAI_PUBLIC_URL=http://$HOST:$PORT KUNAI_PACKS=$PACKS RUST_LOG=warn
export KUNAI_BLOCK_URL=https://blocks.kunai.test KUNAI_KUBO_API=http://127.0.0.1:$RPC KUNAI_DISK_HIGH_WATER_PCT=${KUNAI_DISK_HIGH_WATER_PCT:-90}
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://$HOST:$PORT
"$BIN/kunai-server" serve & SERVER=$!
for _ in $(seq 50); do curl -s "$KUNAI_INSTANCE/healthz" >/dev/null && break; sleep 0.2; done
# No sqlite3 command is needed: many Linux machines have none.
sql() { python3 -I -c 'import sqlite3, sys; [print(r[0]) for r in sqlite3.connect(sys.argv[1]).execute(sys.argv[2])]' "$WORK/data/kunai.db" "$1"; }
size() { ipfs node repo stat --size-only | awk '/RepoSize/ {print $2}'; }
BEFORE=$(size)

mkdir -p "$WORK/folder/sub"
head -c 9000000 /dev/urandom > "$WORK/folder/weights.bin"
for i in $(seq 40); do echo "file $i" > "$WORK/folder/sub/$i.txt"; done
echo "a single text" > "$WORK/text"
pin() { sed -n 's/.*"pin": "\([^"]*\)".*/\1/p' | head -1; }
FOLDER=$("$BIN/kunai" --json publish "$WORK/folder" 2>/dev/null | pin)
TEXT=$("$BIN/kunai" --json publish "$WORK/text" 2>/dev/null | pin)
# Two branches, a merge and a tag, over a few commits.
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_AUTHOR_NAME=A GIT_AUTHOR_EMAIL=a@b GIT_COMMITTER_NAME=A GIT_COMMITTER_EMAIL=a@b
g() { git -C "$WORK/repo" -c init.defaultBranch=main "$@"; }
mkdir "$WORK/repo"; g init -q
for i in 1 2 3 4; do echo "$i" > "$WORK/repo/f$i"; g add -A; g commit -qm "$i"; done
g checkout -qb dev HEAD~2; echo d > "$WORK/repo/d"; g add -A; g commit -qm d
g checkout -q main; g merge -q --no-edit dev; g tag v1 HEAD~2
g checkout -q dev; echo e > "$WORK/repo/d"; g commit -qam e
REPO=$("$BIN/kunai" new); g remote add origin "$REPO"; REPO=${REPO##*/}
PATH=$BIN:$PATH g push -q origin main dev v1 2>"$WORK/err" || fail "push: $(cat "$WORK/err")"
[ -n "$FOLDER" ] && [ -n "$TEXT" ] || fail "publish"
for _ in $(seq 200); do curl -s "http://$OPERATOR/healthz" | grep -q '"kubo_queue":{"depth":0' && break; sleep 0.2; done
curl -s "http://$OPERATOR/healthz" | grep -q '"kubo_queue":{"depth":0' || fail "Kubo's queue did not empty: $(curl -s "http://$OPERATOR/healthz")"
sleep 3 # the provider records

# The tips have provider records and the versions behind them have none: what a
# stranger gets of those it asks of the provider of a tip. Looked at before
# there is one, since a node announces what it fetched.
has() { [ -n "$(docker exec -u ipfs "$P-dht" timeout 10 ipfs routing findprovs -n 1 "$1" 2>/dev/null)" ]; }
TIPS=$(sql "SELECT DISTINCT v.cid FROM versions v JOIN refs r ON r.pin = v.pin AND r.n = v.n WHERE v.pin = '$REPO'")
OLD=$(sql "SELECT cid FROM versions v WHERE pin = '$REPO' AND NOT EXISTS (SELECT 1 FROM refs r WHERE r.pin = v.pin AND r.n = v.n)")
[ "$(echo "$TIPS" | wc -l)" = 3 ] && [ "$(echo "$OLD" | wc -l)" = 4 ] || fail "tips: $TIPS; behind them: $OLD"
for c in $TIPS; do has "$c" || fail "the tip $c is not announced"; done
for c in $OLD; do ! has "$c" || fail "$c is announced and is not a tip"; done
pass "the 3 tips of the repository are announced and the 4 versions behind them are not"

PACKED=$(sql "SELECT count(*) FROM packed")
[ "$PACKS" = off ] && [ "$PACKED" = 0 ] || { [ "$PACKS" = on ] && [ "$PACKED" -gt 40 ]; } || fail "$PACKED blocks are in packs"
# A block as it is stored, or out of its pack.
stored() { cat "$WORK/data/store/ipfs/$1" 2>/dev/null || curl -fsS "$KUNAI_INSTANCE/ipfs/$1?format=raw"; }

for image in "${STRANGERS[@]}"; do
  docker rm -fv "$P-b" >/dev/null 2>&1 || true
  mkdir -p "$WORK/init-b"; cp "$WORK/init/900-test.sh" "$WORK/init-b/"
  docker run -d --name "$P-b" --network "$P" -v "$WORK/init-b:/container-init.d:ro" -e DHT="$DHT" -e RPC_OPEN= -e STRANGER=1 "$image" >/dev/null
  up b 1
  for what in FOLDER TEXT REPO; do
    name=${!what}
    HEAD=$(ipfs b name resolve --nocache "/ipns/$name" 2>&1) || fail "$image: resolve $what: $HEAD"
    T0=$(date +%s)
    # The head record links to the version, that to the tree or text, and so on.
    docker exec -u ipfs "$P-b" timeout 60 ipfs refs -r -u "$HEAD" > "$WORK/refs" 2>"$WORK/err" || fail "$image: $what: $(cat "$WORK/err")"
    echo "${HEAD#/ipfs/}" >> "$WORK/refs"
    WANT=$(sql "SELECT cid FROM held WHERE pin = '$name'" | sort)
    [ "$(sort -u "$WORK/refs")" = "$WANT" ] || fail "$image: $what: got $(sort -u "$WORK/refs" | wc -l) blocks, the pin has $(echo "$WANT" | wc -l)"
    # `ipfs` checks every block it is sent; so does this, against the store.
    for c in $WANT; do
      [ "$(ipfs b block get --offline "$c" | shasum -a 256)" = "$(stored "$c" | shasum -a 256)" ] || fail "$c differs"
    done
    pass "$image resolved a $what's name and fetched all $(echo "$WANT" | wc -l | tr -d ' ') blocks in $(( $(date +%s) - T0 )) s, each matching its hash"
  done
done
SENT=$(ipfs node bitswap stat 2>/dev/null | awk '/blocks sent/ {print $3}')
[ "${SENT:-0}" = 0 ] || fail "kunai's Kubo sent $SENT blocks"
GETS=$(docker logs "$P-web" 2>&1 | grep '"handled request"' | grep -c '"method":"GET"' || true)
[ "$GETS" -gt 0 ] || fail "nothing was read from the block address"
GREW=$(( $(size) - BEFORE ))
[ "$GREW" -lt 1000000 ] || fail "kunai's Kubo grew by $GREW bytes"
for c in $(sql "SELECT cid FROM held WHERE data = 1 AND cid NOT IN (SELECT content_cid FROM versions WHERE tree = 1)"); do
  ! ipfs node block stat --offline "$c" >/dev/null 2>&1 || fail "content block $c is in kunai's Kubo"
done
pass "kunai's Kubo sent 0 blocks (the block address answered $GETS requests), holds no content, and grew by $GREW bytes for $(du -sk "$WORK/data/store" | cut -f1) KiB published; $PACKED blocks were in packs"
echo "stranger: all checks passed"
