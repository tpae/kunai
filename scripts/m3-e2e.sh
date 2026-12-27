#!/usr/bin/env bash
# Milestone 3, with the real binaries: kunai-server next to offline Kubo in
# Docker, and the kunai CLI used the way an agent would use it. Also
# exercises the recovery commands: losing Kubo's datastore and losing the
# index.
# KUNAI_KUBO_CONTAINER, KUNAI_KUBO_RPC_PORT and KUNAI_KUBO_GW_PORT move Kubo.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_E2E_PORT:-8090}
GW=http://127.0.0.1:${KUNAI_KUBO_GW_PORT:-8088}
export KUNAI_OPERATOR_BIND=127.0.0.1:${KUNAI_E2E_OPERATOR_PORT:-8190}
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT
export KUNAI_KUBO_API=http://127.0.0.1:${KUNAI_KUBO_RPC_PORT:-5001} KUNAI_KUBO_OFFLINE=true RUST_LOG=warn
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
unset KUNAI_SEED
scripts/kubo-offline.sh start
SERVER=
cleanup() { [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null; scripts/kubo-offline.sh stop; rm -rf "$WORK"; }
trap cleanup EXIT
start_server() { $BIN/kunai-server serve & SERVER=$!; for _ in $(seq 50); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && return; sleep 0.2; done; echo "server did not start"; exit 1; }
stop_server() { kill "$SERVER"; wait "$SERVER" 2>/dev/null || true; SERVER=; }
start_server
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; exit 1; }
status() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
# Somebody else's machine: no seed.
reader() { KUNAI_CONFIG_DIR=$WORK/reader $BIN/kunai "$@"; }
kubo_done() { for _ in $(seq 300); do curl -s "http://$KUNAI_OPERATOR_BIND/healthz" | grep -q '"kubo_queue":{"depth":0' && return; sleep 0.2; done; echo "FAIL Kubo's queue did not empty"; exit 1; }

# Publish from stdin. The pin's address opens for its owner only.
TEXT=$(printf '# Agent context\n\nUse the staging database.\n')
ADDR=$(echo "$TEXT" | $BIN/kunai publish -)
[[ "$ADDR" == "$KUNAI_INSTANCE/p/k51"* ]] && pass "publish prints the pin's address: $ADDR" || fail "address: $ADDR"
[ "$(status "$ADDR")" = 403 ] && curl -s "$ADDR" | grep -q 'this pin is private' && pass "curl gets 403 and no text" || fail "address without the key"
OUT=$(reader get "$ADDR" 2>&1) && fail "another machine opened the pin"
echo "$OUT" | grep -q 'this pin is private' && pass "another machine's CLI is told that the pin is private" || fail "other machine"
[ "$($BIN/kunai get "$ADDR")" = "$TEXT" ] && pass "the owner's kunai get verifies and decrypts locally" || fail get

# Share it: one curl, and another machine's CLI.
LINK=$($BIN/kunai share "$ADDR" 2>/dev/null)
[[ "$LINK" == "$KUNAI_INSTANCE/s/"* ]] && [ "$(curl -s "$LINK")" = "$TEXT" ] && pass "curl of a share link returns the exact text" || fail "curl of the link"
curl -sD - -o /dev/null "$LINK" | grep -qi '^cache-control: no-store' && pass "its answer is no-store" || fail "cache"
[ "$(reader get "$LINK")" = "$TEXT" ] && pass "kunai get opens the link on another machine" || fail "get by link"

# New version, history, one version by number, JSON output.
J=$(echo 'v1' | $BIN/kunai --json publish --title Notes --share never - 2>/dev/null)
field() { sed -n "s/.*\"$1\": \"\([^\"]*\)\".*/\1/p" | head -1; }
PUB=$(echo "$J" | field address); PIN=$(echo "$J" | field pin); CONTENT1=$(echo "$J" | field content); VERSION1=$(echo "$J" | field version); PUBLINK=$(echo "$J" | field link)
[ -n "$PUB" ] && [ -n "$PIN" ] && [ -n "$CONTENT1" ] && [ -n "$VERSION1" ] && [ -n "$PUBLINK" ] || fail "publish --json: $J"
echo 'v2' | $BIN/kunai update "$PUB" - >/dev/null
[ "$(curl -s "$PUBLINK")" = v2 ] && pass "a share link follows the new version" || fail latest
[ "$(curl -s "$PUBLINK/v/1")" = v1 ] && [ "$($BIN/kunai get "$PUB/v/1")" = v1 ] && pass "version 1 stays readable by number" || fail "version 1"
curl -sD - -o /dev/null "$PUBLINK" | grep -qi '^kunai-number: 2; latest' && pass "provenance headers" || fail headers
[ "$($BIN/kunai history "$PUB" | wc -l)" -eq 2 ] && pass "history: 2 versions" || fail history
kubo_done
# Kubo holds the records and no content. `fetched` makes it the node of
# somebody who has read the pins.
RPC=$KUNAI_KUBO_API/api/v0
curl -s -X POST "$RPC/block/stat?offline=true&arg=$CONTENT1" | grep -q '"Size"' && fail "Kubo holds content" || pass "Kubo holds no content"
curl -s -X POST "$RPC/block/stat?offline=true&arg=$VERSION1" | grep -q '"Size"' && fail "Kubo holds an older version" || pass "Kubo holds the record of the latest version, not of the one before"
fetched() {
  for f in "$KUNAI_DATA"/store/ipfs/bafk*; do
    curl -sf -X POST -F "data=@$f" "$RPC/block/put?cid-codec=raw&mhtype=sha2-256" >/dev/null
  done
  # A node that walked back from the tip has the older version too
  # (scripts/stranger.sh shows the walk). The tip must come from kunai.
  curl -sf -X POST -F "data=@$KUNAI_DATA/store/ipfs/$VERSION1" "$RPC/block/put?cid-codec=dag-cbor&mhtype=sha2-256" >/dev/null
}
fetched
SAID=$($BIN/kunai verify "$PUB" --gateway "$GW"); grep -q 'v2 of 2' <<< "$SAID" && pass "the owner verifies through the gateway of a node that fetched the pin" || fail gateway
curl -s "$GW/ipfs/$CONTENT1?format=raw" > "$WORK/block"
[ -s "$WORK/block" ] && ! grep -qx 'v1' "$WORK/block" && pass "what an IPFS node gets is ciphertext" || fail "the block in Kubo"

# Turn a link off.
NEW=$($BIN/kunai share "$ADDR" --expires never 2>/dev/null)
$BIN/kunai unshare "$ADDR" "$LINK" >/dev/null
[ "$(status "$LINK")" = 404 ] && pass "a link that was turned off is 404" || fail "unshare"
[ "$(curl -s "$NEW")" = "$TEXT" ] && pass "the pin's other link still works" || fail "other link"

# Recovery 1: Kubo loses its datastore. The owner needs no kunai server to read
# from Kubo, so the server is stopped for the check.
kubo_done
scripts/kubo-offline.sh start >/dev/null
$BIN/kunai verify "$PUB" --gateway "$GW" >/dev/null 2>&1 && fail "fresh Kubo should be empty"
$BIN/kunai-server resync-kubo >/dev/null
fetched
stop_server
$BIN/kunai verify "$PUB" --gateway "$GW" >/dev/null && pass "resync-kubo restores the records and IPNS in a fresh Kubo; verified with no kunai server running" || fail resync

# Recovery 2: the index database is lost; the block store has everything
# but the share links, which are in the index alone.
rm -f "$KUNAI_DATA"/kunai.db*
$BIN/kunai-server reindex >/dev/null
start_server
[ "$($BIN/kunai get "$PUB")" = v2 ] && [ "$($BIN/kunai get "$ADDR")" = "$TEXT" ] && pass "reindex rebuilds the index from the block store" || fail reindex
[ "$(status "$NEW")" = 404 ] && [ -z "$($BIN/kunai links "$ADDR" 2>/dev/null)" ] || fail "a share link after reindex"
NEW=$($BIN/kunai share "$ADDR" 2>/dev/null)
[ "$(curl -s "$NEW")" = "$TEXT" ] && pass "share links are gone with the index; the owner makes new ones" || fail "share after reindex"

# Unpin.
PUBLINK=$($BIN/kunai share "$PUB" 2>/dev/null)
VERSION=$($BIN/kunai --json history "$PUB" | field version)
API=$KUNAI_INSTANCE/api/v1
[ "$(status "$PUBLINK") $(status "$API/car/$VERSION") $(status "$KUNAI_INSTANCE/ipfs/$CONTENT1") $(status "$API/ipns/$PIN")" = "200 200 200 200" ] || fail "before the unpin"
$BIN/kunai unpin "$PUB" >/dev/null 2>&1
GOT="link $(status "$PUBLINK"), version $(status "$API/car/$VERSION"), block $(status "$KUNAI_INSTANCE/ipfs/$CONTENT1"), IPNS record $(status "$API/ipns/$PIN")"
[ "$GOT" = "link 404, version 410, block 404, IPNS record 404" ] && curl -s "$API/pins/$PIN" | grep -q '"removed":true' && pass "unpin removes the pin with its links and blocks: $GOT" || fail "unpin: $GOT"
echo "milestone 3 end to end: all checks passed"
