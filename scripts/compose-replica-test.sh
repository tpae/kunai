#!/usr/bin/env bash
# The compose file's replica, run for real: deploy/compose.yaml with its
# `replica` profile and a bucket (MinIO), the data volume destroyed without
# notice, and scripts/restore.sh --replica. Needs the image: scripts/docker-build.sh
# KUNAI_MINIO_BIN and KUNAI_MINIO_IMAGE as in scripts/minio.sh.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
IMG=${KUNAI_IMAGE:-kunai:local}
docker image inspect "$IMG" >/dev/null 2>&1 || { echo "build the image first: scripts/docker-build.sh"; exit 1; }
cargo build --quiet -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_COMPOSE_PORT:-18090}
P=kunai-compose-replica
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
unset KUNAI_SEED
sed -e "s|^KUNAI_PUBLIC_URL=.*|KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT|" -e '/^KUNAI_BLOCKSTORE=/d' deploy/env.example > "$WORK/.env"
cat >> "$WORK/.env" <<ENV
KUNAI_KUBO_OFFLINE=true
KUNAI_DISK_HIGH_WATER_PCT=${KUNAI_DISK_HIGH_WATER_PCT:-90}
KUNAI_BLOCKSTORE=s3
KUNAI_S3_BUCKET=kunai-blocks
KUNAI_S3_ENDPOINT=http://minio:9000
AWS_ACCESS_KEY_ID=kunaitest
AWS_SECRET_ACCESS_KEY=kunaitestsecret
AWS_REGION=us-east-1
KUNAI_REPLICA_BUCKET=kunai-index
KUNAI_REPLICA_PATH=index
KUNAI_REPLICA_ENDPOINT=http://minio:9000
KUNAI_REPLICA_ACCESS_KEY_ID=kunaitest
KUNAI_REPLICA_SECRET_ACCESS_KEY=kunaitestsecret
ENV
MINIO='["minio", "server", "/tmp/data"]' MIMG=${KUNAI_MINIO_IMAGE:-$(sed -n 's/^IMAGE=.*:-\(.*\)}$/\1/p' scripts/minio.sh)} MNT=
if [ -n "${KUNAI_MINIO_BIN:-}" ]; then MIMG=$IMG MNT="volumes: [\"$KUNAI_MINIO_BIN:/usr/local/bin/minio:ro\"]"; fi
cat > "$WORK/override.yaml" <<YAML
services:
  kubo:
    command: ["daemon", "--migrate=true", "--offline"]
    ports: !override
      - "127.0.0.1:$PORT:8080"
      - "127.0.0.1:$((PORT + 1)):8090"
  kunai:
    env_file: !override $WORK/.env
  litestream:
    env_file: !override $WORK/.env
    ports: !override ["127.0.0.1:$((PORT + 3)):9090"]
  minio:
    image: $MIMG
    entrypoint: $MINIO
    # \`up --wait\` refuses a container whose check is turned off.
    healthcheck: { test: ["CMD", "minio", "--version"], interval: 2s }
    environment: { MINIO_ROOT_USER: kunaitest, MINIO_ROOT_PASSWORD: kunaitestsecret, MINIO_UPDATE: "off" }
    ports: ["127.0.0.1:$((PORT + 2)):9000"]
    $MNT
YAML
DC=(docker compose -p $P -f deploy/compose.yaml -f "$WORK/override.yaml" --profile replica)
cleanup() { "${DC[@]}" down -v >/dev/null 2>&1 || true; rm -rf "${WORK:?}"; }
trap cleanup EXIT
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; "${DC[@]}" logs --tail 30 kunai litestream >&2 || true; exit 1; }
up() { "${DC[@]}" up -d --no-build --wait --wait-timeout 120 >"$WORK/up" 2>&1 || { cat "$WORK/up"; fail "the stack did not start"; }; }

# Off unless asked for.
docker compose -p $P -f deploy/compose.yaml -f "$WORK/override.yaml" config --services | grep -q litestream && fail "the replica is not optional"
pass "without its profile there is no litestream"
"${DC[@]}" up -d --no-build minio >/dev/null 2>&1 || fail minio
export AWS_ACCESS_KEY_ID=kunaitest AWS_SECRET_ACCESS_KEY=kunaitestsecret AWS_REGION=us-east-1
for b in kunai-blocks kunai-index; do
  for _ in $(seq 50); do python3 -I scripts/s3-bucket.py "http://127.0.0.1:$((PORT + 2))" $b 2>/dev/null && continue 2; sleep 0.2; done
  fail "no bucket $b"
done
up
[ "$("${DC[@]}" ps --format '{{.Service}}' | sort | tr '\n' ' ')" = "kubo kunai litestream minio " ] || fail "$("${DC[@]}" ps)"
LINK=$(printf 'before the disk\n' | "$BIN/kunai" --json publish --share never - 2>/dev/null | sed -n 's/.*"link": "\([^"]*\)".*/\1/p')
[ "$(curl -s "$LINK")" = "before the disk" ] || fail publish
sleep 4
curl -s "http://127.0.0.1:$((PORT + 3))/metrics" | grep -q '^litestream_replica_operation_total' && pass "its metrics are on their port" || fail "no metrics"
"${DC[@]}" kill kunai litestream >/dev/null 2>&1
"${DC[@]}" rm -f kunai litestream >/dev/null 2>&1
docker volume rm ${P}_kunai >/dev/null
pass "the data volume is gone, and nothing was stopped before"
KUNAI_COMPOSE="${DC[*]}" scripts/restore.sh --replica > "$WORK/restore" 2>&1 || { cat "$WORK/restore"; fail restore; }
up
[ "$(curl -s "$LINK")" = "before the disk" ] && pass "restored from the replica: the pin and its share link work" || { cat "$WORK/restore"; fail "after the restore"; }
printf 'after the disk\n' | "$BIN/kunai" publish - >/dev/null 2>&1 && pass "and new pins are taken" || fail "publish after the restore"
sleep 4
"${DC[@]}" logs litestream 2>&1 | grep -i 'level=ERROR' && fail "litestream complains"
"${DC[@]}" run --rm --no-deps -T litestream restore -config /etc/litestream.yml -force -o /data/look.db /data/kunai.db >/dev/null 2>&1 && pass "the copying goes on" || fail "no copy after the restore"
echo "session 11 replica in compose: all checks passed"
