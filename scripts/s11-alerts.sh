#!/usr/bin/env bash
# The alert rules, loaded into a real Prometheus (its image, pinned):
#   - promtool runs deploy/alerts.test.yml, and every alert has a test there;
#   - Prometheus scrapes a kunai-server and a Litestream, loads the rules, and
#     has every metric that a rule names;
#   - three alerts fire for a real reason: a canary whose block address is dead,
#     a block that the store lost, and a replica that is stopped.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
IMAGE=${KUNAI_PROMETHEUS_IMAGE:-prom/prometheus@sha256:a6f2ddb4d32d78318cb4b13444db5bc15121785be19b74599ae1067a9a20761c} # v3.17.0
WORK=$(mktemp -d) PORT=${KUNAI_ALERTS_PORT:-18190} NAME=kunai-s11-prometheus
PIDS=()
export KUNAI_MINIO_PORT=$((PORT + 4)) KUNAI_MINIO_CONTAINER=kunai-s11-alerts-minio
cleanup() { scripts/minio.sh stop || true; for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done; docker rm -f "$NAME" >/dev/null 2>&1 || true; rm -rf "${WORK:?}"; }
trap cleanup EXIT
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; docker logs --tail 20 "$NAME" 2>&1 || true; tail -5 "$WORK/server.log" "$WORK/litestream.log" 2>/dev/null || true; exit 1; }

docker run --rm --entrypoint promtool -v "$PWD/deploy:/d:ro" -w /d "$IMAGE" test rules alerts.test.yml >"$WORK/test" 2>&1 || { cat "$WORK/test"; fail "promtool test rules"; }
for a in $(grep -o 'alert: [A-Za-z]*' deploy/alerts.yml | cut -d' ' -f2); do
  grep -q "name: $a fires" deploy/alerts.test.yml && grep -q "name: $a is quiet" deploy/alerts.test.yml || fail "$a has no test"
done
pass "promtool: $(grep -c 'alertname:' deploy/alerts.test.yml) tests of $(grep -c 'alert: ' deploy/alerts.yml) alerts"

cargo build --quiet -p kunai-server -p kunai-cli
LITESTREAM=${KUNAI_LITESTREAM_BIN:-$(scripts/litestream.sh)}
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_OPERATOR_BIND=127.0.0.1:$((PORT + 1)) KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT
KUNAI_CANARY_SECS=1 KUNAI_SAMPLE_SECS=1 KUNAI_BLOCK_URL=http://127.0.0.1:9 KUNAI_DISK_HIGH_WATER_PCT=99 \
  target/debug/kunai-server serve >"$WORK/server.log" 2>&1 & PIDS+=($!)
for _ in $(seq 100); do curl -sf "http://$KUNAI_BIND/healthz" >/dev/null && break; sleep 0.1; done
# To a bucket: Litestream counts what it sends only there.
scripts/minio.sh start >/dev/null; eval "$(scripts/minio.sh env)"
python3 -I scripts/s3-bucket.py "$KUNAI_TEST_S3" index
cat > "$WORK/litestream.yml" <<Y
addr: 127.0.0.1:$((PORT + 2))
dbs: [{ path: "$KUNAI_DATA/kunai.db", replica: { type: s3, bucket: index, path: index, endpoint: "$KUNAI_TEST_S3", sync-interval: 1s } }]
Y
"$LITESTREAM" replicate -config "$WORK/litestream.yml" >"$WORK/litestream.log" 2>&1 & LS=$!; PIDS+=($LS)
# The times are for people; here a second does.
mkdir "$WORK/p"; sed -E 's/for: [0-9]+[mh]/for: 1s/' deploy/alerts.yml > "$WORK/p/alerts.yml"
cat > "$WORK/p/prometheus.yml" <<Y
global: { scrape_interval: 1s, evaluation_interval: 1s }
rule_files: [alerts.yml]
scrape_configs:
  - { job_name: kunai, static_configs: [{ targets: ["127.0.0.1:$((PORT + 1))"] }] }
  - { job_name: litestream, static_configs: [{ targets: ["127.0.0.1:$((PORT + 2))"] }] }
Y
chmod -R a+rX "$WORK"
docker rm -f "$NAME" >/dev/null 2>&1 || true
docker run -d --name "$NAME" --network host -v "$WORK/p:/p:ro" "$IMAGE" --config.file=/p/prometheus.yml --storage.tsdb.path=/tmp/tsdb \
  --web.listen-address="127.0.0.1:$((PORT + 3))" >/dev/null
API=http://127.0.0.1:$((PORT + 3))/api/v1
for _ in $(seq 100); do curl -sf "http://127.0.0.1:$((PORT + 3))/-/ready" >/dev/null && break; sleep 0.1; done
LOADED=$(curl -s "$API/rules" | grep -o '"type":"alerting"' | wc -l)
[ "$LOADED" = "$(grep -c 'alert: ' deploy/alerts.yml)" ] && pass "Prometheus has loaded all $LOADED rules" || fail "$LOADED rules loaded"
has() { curl -sG "$API/query" --data-urlencode "query=$1" | grep -q '"value":'; }
for m in $(grep -oE '(kunai|litestream)_[a-z_]+' deploy/alerts.yml | sort -u); do
  # A counter that has a label for each status is there once there was one.
  for _ in $(seq 60); do has "$m" && continue 2; sleep 0.25; done
  fail "no such metric: $m"
done
pass "every metric that a rule names is there"
fires() { for _ in $(seq 100); do curl -s "$API/alerts" | grep -oE '"alertname":"[A-Za-z]+"[^}]*}[^}]*}[^}]*"state":"firing"' | grep -q "\"$1\"" && return; sleep 0.2; done; curl -s "$API/alerts"; fail "$1 does not fire"; }
fires KunaiCanaryFails; pass "KunaiCanaryFails fires for a block address that is dead"
curl -s "$API/alerts" | grep -q KunaiIndexAndStoreDisagree && fail "a false alarm"
export KUNAI_CONFIG_DIR=$WORK/cli
echo hello | target/debug/kunai --instance "$KUNAI_PUBLIC_URL" publish - >/dev/null 2>&1 || fail publish
sleep 1; find "$KUNAI_DATA/store/ipns" -type f -delete
fires KunaiIndexAndStoreDisagree; pass "KunaiIndexAndStoreDisagree fires for a record that the store lost"
kill "$LS"; fires KunaiReplicaDown; pass "KunaiReplicaDown fires for a Litestream that is stopped"
echo "session 11 alerts: all checks passed"
