#!/usr/bin/env bash
# What held requests cost one server (docs/protocol.md, "Following a link"): memory for
# each, and the time from a publish to the last waiter's first byte. Release
# build, client and server on this machine, the caps raised to the number asked.
#   scripts/waits-load.sh [holds]     default 10000
# Fails when a hold takes over 64 KiB or the last waiter over 5 s: far above
# what is measured, to notice a change of kind and not of machine.
set -euo pipefail
cd "$(dirname "$0")/.."
N=${1:-10000} PORT=${KUNAI_WAITS_PORT:-8241}
[ "$(ulimit -n)" -ge $((N + 1000)) ] || ulimit -n $((N + 1000)) || { echo "FAIL needs $((N + 1000)) open files (ulimit -n)"; exit 1; }
cargo build --quiet --release -p kunai-server -p kunai-tools --bin kunai-server --bin kunai-waits
WORK=$(mktemp -d) PID=
export KUNAI_CONFIG_DIR=$WORK/cfg NO_PROXY=127.0.0.1
trap '[ -z "$PID" ] || kill "$PID" 2>/dev/null; rm -rf "$WORK"' EXIT
OUT=${KUNAI_WAITS_REPORT:-target/waits-report.jsonl}
: > "$OUT"
run() { # name, arguments
  local d=$WORK/$1; shift
  PID=$(scripts/load-server.sh "$d" "$PORT" KUNAI_MAX_CONNECTIONS=$((N + 500)) KUNAI_MAX_CONNECTIONS_PER_IP=$((N + 500)) \
    KUNAI_WAITS="$N" KUNAI_WAITS_PER_LINK="$N" KUNAI_WAITS_PER_IP="$N" KUNAI_WAIT_MAX=300 KUNAI_HEADER_TIMEOUT_SECS=60)
  target/release/kunai-waits --base "http://127.0.0.1:$PORT" --pid "$PID" --holds "$N" "$@" | tee -a "$OUT"
  kill "$PID"; while kill -0 "$PID" 2>/dev/null; do sleep 0.1; done; PID=
}
run one-link --by after
run tags --by tag
run lookup --by lookup
run spread --by after --pins 100
python3 -I - "$OUT" <<'PY'
import json, sys
bad = []
for l in map(json.loads, open(sys.argv[1])):
    k, last = l["kib_per_hold_with_its_connection"], l["ms_after_the_publish_was_answered"]["last"]
    print(f"ok   {l['holds']} by {l['by']} over {l['pins']} pin(s): {k:.1f} KiB each, the last of {l['woken']} woken {last:.0f} ms after the publish")
    if k > 64 or last > 5000: bad.append(l)
if bad: sys.exit(f"FAIL {bad}")
PY
