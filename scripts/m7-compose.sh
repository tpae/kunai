#!/usr/bin/env bash
# Milestone 7: the self-host setup, run for real. Starts deploy/compose.yaml
# (with Kubo offline: there is no IPFS network here) and checks that:
#   - kunai serves, publishes, and pins in Kubo inside the stack;
#   - Kubo's RPC and gateway are not reachable from outside its namespace;
#   - only kunai's HTTP port and the swarm port are published;
#   - kunai runs as a non-root user and survives a restart;
#   - a backup taken from the running stack restores after the data volume is lost;
#   - no key appears in the logs.
# Needs the image: scripts/docker-build.sh
set -euo pipefail
cd "$(dirname "$0")/.."
docker image inspect kunai:local >/dev/null 2>&1 || { echo "build the image first: scripts/docker-build.sh"; exit 1; }
cargo build --quiet -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_COMPOSE_PORT:-18080}
P=kunai-m7-test
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
sed "s|^KUNAI_PUBLIC_URL=.*|KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT|" deploy/env.example > "$WORK/.env"
echo "KUNAI_KUBO_OFFLINE=true" >> "$WORK/.env"
# Test override: no IPFS network here, so Kubo runs offline, and the ports
# move out of the way of anything else on this machine.
cat > "$WORK/override.yaml" <<YAML
services:
  kubo:
    command: ["daemon", "--migrate=true", "--offline"]
    ports: !override
      - "127.0.0.1:$PORT:8080"
      - "127.0.0.1:14001:4001/tcp"
  kunai:
    env_file: !override $WORK/.env
YAML
DC=(docker compose -p $P -f deploy/compose.yaml -f "$WORK/override.yaml")
cleanup() { "${DC[@]}" down -v >/dev/null 2>&1 || true; rm -rf "$WORK"; }
trap cleanup EXIT
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; "${DC[@]}" logs --tail 30 >&2 || true; exit 1; }
kubo_done() { for _ in $(seq 300); do curl -s "$KUNAI_INSTANCE/healthz" | grep -q '"depth":0' && return; sleep 0.2; done; echo "FAIL Kubo's queue did not empty"; exit 1; }
up() { "${DC[@]}" up -d --no-build --wait --wait-timeout 120 >/dev/null 2>&1 || fail "stack did not become healthy"; }

up
pass "stack up; both services healthy (Kubo: ipfs id; kunai: kunai-server healthcheck)"
curl -sf "$KUNAI_INSTANCE/healthz" | grep -q '"kubo":"ok"' && pass "kunai reaches Kubo at 127.0.0.1:5001 in the shared namespace" || fail healthz

# Publish through the stack.
LINK=$(printf 'compose private\n' | $BIN/kunai publish -)
PUB=$(printf 'compose public\n' | $BIN/kunai --json publish --public -)
PUBLINK=$(echo "$PUB" | sed -n 's/.*"latest": "\(.*\)".*/\1/p')
CONTENT=$(echo "$PUB" | sed -n 's/.*"content": "\(.*\)".*/\1/p')
[ "$(curl -s "$LINK")" = "compose private" ] && [ "$(curl -s "$PUBLINK")" = "compose public" ] && pass "publish and read through the stack" || fail publish
kubo_done
"${DC[@]}" exec -T kubo ipfs pin ls --type=direct "$CONTENT" >/dev/null && pass "content pinned in the stack's Kubo" || fail "not pinned"

# Exposure.
API=$("${DC[@]}" exec -T kubo ipfs config Addresses.API | tr -d '\r')
GW=$("${DC[@]}" exec -T kubo ipfs config Addresses.Gateway | tr -d '\r')
[ "$API" = /ip4/127.0.0.1/tcp/5001 ] && [ "$GW" = /ip4/127.0.0.1/tcp/8081 ] && pass "Kubo RPC and gateway listen on 127.0.0.1 only ($API, $GW)" || fail "kubo addresses: $API $GW"
IP=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$("${DC[@]}" ps -q kubo)")
for port in 5001 8081; do
  curl -s -m 3 -o /dev/null "http://$IP:$port/" && fail "Kubo port $port answers on the container address $IP"
done
pass "from outside the namespace, $IP:5001 and $IP:8081 refuse connections"
PUBLISHED=$(docker inspect -f '{{range $p, $b := .NetworkSettings.Ports}}{{if $b}}{{$p}} {{end}}{{end}}' "$("${DC[@]}" ps -q kubo)")
[ "$(echo $PUBLISHED | tr ' ' '\n' | sort | tr '\n' ' ')" = "4001/tcp 8080/tcp " ] && pass "published ports: $PUBLISHED(kunai HTTP and swarm only)" || fail "published: $PUBLISHED"
printf 'services:\n  kunai:\n    env_file: !override %s\n' "$WORK/.env" > "$WORK/envonly.yaml"
[ "$(docker compose -p $P -f deploy/compose.yaml -f "$WORK/envonly.yaml" config --format json | python3 -c 'import json,sys; c=json.load(sys.stdin); print(sorted(str(p.get("target"))+"/"+p.get("protocol","tcp") for p in c["services"]["kubo"]["ports"]))')" = "['4001/tcp', '4001/udp', '8080/tcp']" ] && pass "the shipped compose.yaml publishes 8080, 4001/tcp, 4001/udp and nothing else" || fail "compose.yaml ports"
[ "$("${DC[@]}" exec -T kunai id -u | tr -d '\r')" = 10001 ] && pass "kunai runs as uid 10001, not root" || fail "uid"

# Restart keeps data.
"${DC[@]}" restart >/dev/null 2>&1; up
[ "$(curl -s "$LINK")" = "compose private" ] && pass "data survives a restart" || fail restart

# Backup from the running stack, lose the data volume, restore.
"${DC[@]}" exec -T kunai kunai-server backup /data/backup | grep -q 'blocks copied' || fail backup
"${DC[@]}" cp kunai:/data/backup "$WORK/backup" >/dev/null 2>&1
chmod -R a+rX "$WORK/backup"
"${DC[@]}" stop kunai >/dev/null 2>&1
"${DC[@]}" rm -f kunai >/dev/null 2>&1
docker volume rm ${P}_kunai >/dev/null
"${DC[@]}" run --rm --no-deps -v "$WORK/backup:/backup:ro" kunai restore /backup >/dev/null 2>&1 || fail restore
"${DC[@]}" run --rm --no-deps kunai resync-kubo >/dev/null 2>&1 || fail resync
up
[ "$(curl -s "$LINK")" = "compose private" ] && [ "$(curl -s "$PUBLINK")" = "compose public" ] && pass "backup restored after losing the data volume" || fail "after restore"
printf 'after restore\n' | $BIN/kunai update "$PUBLINK" - >/dev/null && [ "$(curl -s "$PUBLINK")" = "after restore" ] && pass "publishing continues on the restored instance" || fail "update after restore"

# No key in any log.
KEY=${LINK#*\?k=}
# Into a file first: `logs | grep -q` can fail when grep finds a match and stops
# reading, which with pipefail would hide a key that is there.
"${DC[@]}" logs > "$WORK/logs" 2>&1
[ -s "$WORK/logs" ] || fail "no logs"
grep -q -- "$KEY" "$WORK/logs" && fail "the link key is in the logs"
grep -q 'GET /p/.*?…' "$WORK/logs" && pass "logs show the query as ?… and never the key" || fail "no request log lines"
echo "milestone 7 compose: all checks passed"
