#!/usr/bin/env bash
# Milestone 2, offline: check that kunai-ipns-measure reports what really
# happened. A fake gateway in front of offline Kubo injects known faults (a
# propagation lag, failures, latency, corrupt records, an outage) and logs
# every response it sends. The tool's CSV must agree with that log exactly,
# and its summary must report each fault. This does NOT measure IPNS on the
# real network: that is scripts/ipns-measure.sh, on a server with a public IP.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
cargo build -q -p kunai-tools --bin kunai-ipns-measure
M=$ROOT/target/debug/kunai-ipns-measure
export KUNAI_KUBO_API=http://127.0.0.1:${KUNAI_KUBO_RPC_PORT:-5001}
WORK=$(mktemp -d)
FAKE_PORT=${KUNAI_FAKE_GW_PORT:-8099}
FAKE=
cleanup() { [ -n "$FAKE" ] && kill "$FAKE" 2>/dev/null; "$ROOT/scripts/kubo-offline.sh" stop; rm -rf "$WORK"; }
trap cleanup EXIT
scripts/kubo-offline.sh start
python3 -I tools/kunai-tools/tests/fake_gateway.py "$FAKE_PORT" "http://127.0.0.1:${KUNAI_KUBO_GW_PORT:-8088}" "$WORK/fake.log" & FAKE=$!
for _ in $(seq 50); do curl -sf -o /dev/null "http://127.0.0.1:$FAKE_PORT/health" && break; sleep 0.1; done
curl -sf -o /dev/null "http://127.0.0.1:$FAKE_PORT/health" || { echo "fake gateway did not start"; exit 1; }
G=http://127.0.0.1:$FAKE_PORT
cd "$WORK"
"$M" setup --pins 3 --offline --kubo "$KUNAI_KUBO_API"
# Two updates (at 12 s and 24 s), a republish every 7 s, a regular round every
# 4 s, follow-ups every second for 10 s after each update.
"$M" run --offline --kubo "$KUNAI_KUBO_API" --duration 34 --interval 4 --update 12 --republish 7 --timeout 5 \
  --followups 1,2,3,4,5,6,7,8,9,10 \
  --gateway "$G/good" --gateway "$G/lag4" --gateway "$G/flaky" --gateway "$G/slow300" \
  --gateway "$G/corrupt" --delegated "$G/down" --delegated "$G/good" 2> >(tee run.err >&2)
"$M" summary
if grep -q "skipped" run.err 2>/dev/null; then echo "FAIL the tool skipped a round"; exit 1; fi
"$M" summary --json > summary.json
python3 -I "$ROOT/tools/kunai-tools/tests/check_measure.py" summary.json ipns-measure.csv fake.log

# The script you run on the real server, run once here end to end (offline
# Kubo, fake gateway) so it cannot rot unnoticed.
echo "=== scripts/ipns-measure.sh, short offline run"
export KUNAI_MEASURE_DIR=$WORK/script KUNAI_OFFLINE=1 KUNAI_PINS=2 KUNAI_DURATION=8 KUNAI_INTERVAL=2 \
  KUNAI_UPDATE=4 KUNAI_REPUBLISH=3 KUNAI_FOLLOWUPS=1,2 KUNAI_GATEWAYS="$G/good" KUNAI_DELEGATED="$G/good"
"$ROOT/scripts/ipns-measure.sh" setup
"$ROOT/scripts/ipns-measure.sh" run
"$ROOT/scripts/ipns-measure.sh" summary --json > script-summary.json
python3 -I - script-summary.json <<'PY'
import json, sys
s = json.load(open(sys.argv[1]))
ok = len(s["targets"]) == 2 and all(t["resolved_pct"] == 100.0 and t["updates"] == 2 and t["updates_never_seen"] == 0 for t in s["targets"])
print(("ok  " if ok else "FAIL") + " ipns-measure.sh setup, run and summary work:", [(t["target"], t["resolved_pct"], t["updates"]) for t in s["targets"]])
sys.exit(0 if ok else 1)
PY
echo "milestone 2: the measurement tool agrees with the fake gateway's own log"
