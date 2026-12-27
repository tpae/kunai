#!/usr/bin/env bash
# Milestone 7: the self-host setup, run for real. Starts deploy/compose.yaml
# (with Kubo offline: there is no IPFS network here) and checks that:
#   - kunai serves, publishes, and pins in Kubo inside the stack;
#   - Kubo's RPC and gateway are not reachable from outside its namespace;
#   - only kunai's HTTP port and the swarm port are published;
#   - kunai runs as a non-root user and survives a restart;
#   - a backup taken from the running stack restores after the data volume is lost;
#     without its share links, unless the operator keeps them;
#   - a share link's token never appears in the logs, not even one pasted into
#     a wrong address.
# Needs the image: scripts/docker-build.sh
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
docker image inspect "${KUNAI_IMAGE:-kunai:local}" >/dev/null 2>&1 || { echo "build the image first: scripts/docker-build.sh"; exit 1; }
cargo build --quiet -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_COMPOSE_PORT:-18080}
OPERATOR=127.0.0.1:$((PORT + 1))
P=kunai-m7-test
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
unset KUNAI_SEED
sed "s|^KUNAI_PUBLIC_URL=.*|KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT|" deploy/env.example > "$WORK/.env"
echo "KUNAI_KUBO_OFFLINE=true" >> "$WORK/.env"
# A CI machine may be nearly full before the test starts.
echo "KUNAI_DISK_HIGH_WATER_PCT=${KUNAI_DISK_HIGH_WATER_PCT:-90}" >> "$WORK/.env"
# Test override: no IPFS network here, so Kubo runs offline, and the ports
# move out of the way of anything else on this machine.
cat > "$WORK/override.yaml" <<YAML
services:
  kubo:
    command: ["daemon", "--migrate=true", "--offline"]
    ports: !override
      - "127.0.0.1:$PORT:8080"
      - "$OPERATOR:8090"
      - "127.0.0.1:14001:4001/tcp"
  kunai:
    env_file: !override $WORK/.env
YAML
DC=(docker compose -p $P -f deploy/compose.yaml -f "$WORK/override.yaml")
cleanup() { "${DC[@]}" down -v >/dev/null 2>&1 || true
  # The backup belongs to the container's user, whom only root can clean up after.
  docker run --rm --user 0 --entrypoint chown -v "$WORK:/work" "${KUNAI_IMAGE:-kunai:local}" -R "$(id -u)" /work >/dev/null 2>&1 || true
  rm -rf "$WORK"; }
trap cleanup EXIT
pass() { echo "ok   $*"; }
code() { curl -s -o /dev/null -w '%{http_code}' "$1"; }
fail() { echo "FAIL $*"; "${DC[@]}" logs --tail 30 >&2 || true; exit 1; }
kubo_done() { for _ in $(seq 300); do curl -s "http://$OPERATOR/healthz" | grep -q '"kubo_queue":{"depth":0' && return; sleep 0.2; done; echo "FAIL Kubo's queue did not empty"; exit 1; }
up() { "${DC[@]}" up -d --no-build --wait --wait-timeout 120 >/dev/null 2>&1 || fail "stack did not become healthy"; }

# Before it serves: the configuration, the volume and Kubo, as docs/runbook-deploy.md does it.
"${DC[@]}" up -d --no-build --wait --wait-timeout 120 kubo >/dev/null 2>&1 || fail "Kubo did not start"
SAID=$("${DC[@]}" run --rm -T kunai check 2>&1) || fail "check: $SAID"
grep -q 'is Kubo 0\.' <<<"$SAID" && pass "kunai-server check passes before the start, and reaches Kubo" || fail "check: $SAID"
up
SAID=$("${DC[@]}" run --rm --no-deps -T kunai check 2>&1) && grep -q 'a kunai-server is running' <<<"$SAID" && pass "and beside the running server" || fail "check: $SAID"
pass "stack up; both services healthy (Kubo: ipfs id; kunai: kunai-server healthcheck)"
curl -sf "http://$OPERATOR/healthz" | grep -q '"kubo":"ok"' && pass "kunai reaches Kubo at 127.0.0.1:5001 in the shared namespace" || fail healthz

# Publish and share through the stack.
JSON=$(printf 'compose one\n' | $BIN/kunai --json publish --share never - 2>"$WORK/err") || fail "publish: $(cat "$WORK/err")"
field() { sed -n "s/.*\"$1\": \"\([^\"]*\)\".*/\1/p" <<<"$JSON" | head -1; }
ADDR=$(field address); LINK=$(field link); CONTENT=$(field content); VERSION=$(field version)
OTHER=$(printf 'compose two\n' | $BIN/kunai publish -)
[ "$($BIN/kunai get "$ADDR")" = "compose one" ] && [ "$($BIN/kunai get "$OTHER")" = "compose two" ] && pass "publish and read through the stack" || fail publish
[ "$(curl -s "$LINK")" = "compose one" ] && [ "$(code "$ADDR")" = 403 ] && [ "$(code "$OTHER")" = 403 ] && pass "curl reads through a share link and nothing without one" || fail "share link"
kubo_done
"${DC[@]}" exec -T kubo ipfs pin ls --type=direct "$VERSION" >/dev/null && pass "the record is pinned in the stack's Kubo" || fail "not pinned"
"${DC[@]}" exec -T kubo ipfs block stat --offline "$CONTENT" >/dev/null 2>&1 && fail "Kubo holds content" || pass "and the content is not in it"
[ "$("${DC[@]}" exec -T kubo ipfs config Bitswap.ServerEnabled | tr -d '\r')" = false ] && pass "Bitswap is off" || fail bitswap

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
[ "$(echo $PUBLISHED | tr ' ' '\n' | sort | tr '\n' ' ')" = "4001/tcp 8080/tcp 8090/tcp " ] && pass "published ports: $PUBLISHED(kunai HTTP, the operator's address and swarm only)" || fail "published: $PUBLISHED"
printf 'services:\n  kunai:\n    env_file: !override %s\n' "$WORK/.env" > "$WORK/envonly.yaml"
[ "$(docker compose -p $P -f deploy/compose.yaml -f "$WORK/envonly.yaml" config --format json | python3 -c 'import json,sys; c=json.load(sys.stdin); print(sorted((p["host_ip"]+":" if "host_ip" in p else "")+str(p.get("target"))+"/"+p.get("protocol","tcp") for p in c["services"]["kubo"]["ports"]))')" = "['127.0.0.1:8080/tcp', '127.0.0.1:8090/tcp', '4001/tcp', '4001/udp']" ] && pass "the shipped compose.yaml publishes 8080 and 8090 on 127.0.0.1, 4001/tcp and 4001/udp, and nothing else" || fail "compose.yaml ports"
[ "$("${DC[@]}" exec -T kunai id -u | tr -d '\r')" = 10001 ] && pass "kunai runs as uid 10001, not root" || fail "uid"

# Restart keeps data.
"${DC[@]}" restart > "$WORK/restart" 2>&1 || { cat "$WORK/restart"; "${DC[@]}" ps -a; "${DC[@]}" logs --tail 5 kunai; fail restart; }; up
[ "$(curl -s "$LINK")" = "compose one" ] && pass "data and share links survive a restart" || fail restart

# Backup from the running stack, lose the data volume, restore.
export KUNAI_COMPOSE="${DC[*]}"
scripts/backup.sh "$WORK/backup" > "$WORK/backup.log" 2>&1 && grep -q 'missing from the store 0' "$WORK/backup.log" || { cat "$WORK/backup.log"; fail backup; }
scripts/backup.sh "$WORK/backup" 2>/dev/null | grep -q 'blocks copied 0,' || fail "a second backup copies again"
"${DC[@]}" stop kunai >/dev/null 2>&1
"${DC[@]}" rm -f kunai >/dev/null 2>&1
docker volume rm ${P}_kunai >/dev/null
scripts/restore.sh "$WORK/backup" > "$WORK/restore" 2>&1 || { cat "$WORK/restore"; fail restore; }
grep -q 'dropped 1 share links' "$WORK/restore" || fail "restore does not say what it dropped: $(cat "$WORK/restore")"
up
[ "$($BIN/kunai get "$ADDR")" = "compose one" ] && [ "$($BIN/kunai get "$OTHER")" = "compose two" ] && pass "backup restored after losing the data volume" || fail "after restore"
[ "$(code "$LINK")" = 404 ] && pass "share links are not restored" || fail "a share link after restore: $(code "$LINK")"
printf 'after restore\n' | $BIN/kunai update "$OTHER" - >/dev/null && LINK2=$($BIN/kunai share "$OTHER" 2>/dev/null) && [ "$(curl -s "$LINK2")" = "after restore" ] && pass "publishing and sharing continue on the restored instance" || fail "update after restore"
scripts/restore.sh "$WORK/backup" --force --keep-grants > "$WORK/restore" 2>&1 || { cat "$WORK/restore"; fail "restore --keep-grants"; }
up
[ "$(curl -s "$LINK")" = "compose one" ] && pass "restore --keep-grants brings them back" || fail "a kept link: $(code "$LINK")"

# No token in any log. (Restarting makes no new container, so these logs start
# after the volume was lost: use the links once more.)
code "$KUNAI_INSTANCE/p/${LINK##*/s/}" >/dev/null; code "$KUNAI_INSTANCE/${LINK##*/s/}" >/dev/null; code "$LINK2" >/dev/null
"${DC[@]}" logs > "$WORK/logs" 2>&1
[ -s "$WORK/logs" ] || fail "no logs"
for l in "$LINK" "$LINK2"; do grep -qF -- "${l##*/s/}" "$WORK/logs" && fail "a share link's token is in the logs"; done
# deploy/env.example asks for the JSON form.
grep -q '"method":"GET","route":"/s/{\*rest}"' "$WORK/logs" && pass "the logs have the route of a share link and never its token" || fail "no request log lines"
echo "milestone 7 compose: all checks passed"
