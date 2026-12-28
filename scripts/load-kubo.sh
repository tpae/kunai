#!/usr/bin/env bash
# What a large instance costs Kubo (docs/performance.md): <pins> real pins of
# <versions> versions each, every version waiting in the queue, and an offline
# Kubo that has none of them. Measures how fast the queue empties, what
# a publish costs meanwhile, how long listing the pinned set takes (what the daily
# announcement goes through), one IPNS republish cycle, and memory and disk.
#   scripts/load-kubo.sh <pins> <versions> [port] [seconds to wait for the queue]
# There is no IPFS network here: what an announcement or a put costs on it
# is not measured.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
PINS=${1:?usage: $0 <pins> <versions> [port] [seconds]} VERSIONS=${2:?} PORT=${3:-8360} LIMIT=${4:-36000}
cargo build --quiet --release -p kunai-server -p kunai-tools
export KUNAI_KUBO_CONTAINER=kunai-kubo-load KUNAI_KUBO_RPC_PORT=$((PORT + 5)) KUNAI_KUBO_GW_PORT=$((PORT + 6))
RPC=http://127.0.0.1:$KUNAI_KUBO_RPC_PORT
D=${KUNAI_LOAD_DIR:-$(mktemp -d)}/kubo-$PINS-$VERSIONS; mkdir -p "$D"
trap 'kill ${PID:-} 2>/dev/null || true; scripts/kubo-offline.sh stop; rm -rf "$D" "$D.log"' EXIT
KUNAI_DATA=$D RUST_LOG=error target/release/kunai-server removals >/dev/null
target/release/kunai-synth pins "$D" "$PINS" "$VERSIONS"
scripts/kubo-offline.sh start >/dev/null
docker exec "$KUNAI_KUBO_CONTAINER" ipfs config Provide.Strategy pinned
docker restart "$KUNAI_KUBO_CONTAINER" >/dev/null
until curl -sf -X POST "$RPC/api/v0/version" >/dev/null; do sleep 0.3; done
memory() { docker stats --no-stream --format '{{.MemUsage}}, {{.CPUPerc}} CPU' "$KUNAI_KUBO_CONTAINER"; }
health() { curl -sf "http://127.0.0.1:$((PORT + 1))/healthz"; }
field() { python3 -c 'import json,sys
v=json.load(sys.stdin)
for k in sys.argv[1].split("."): v=(v or {}).get(k)
print(v)' "$1"; }
pinned() {
  local t; t=$(date +%s%N)
  echo "  pinned set: $(curl -sf -X POST "$RPC/api/v0/pin/ls?type=direct&stream=true" | grep -o '"Cid"' | wc -l) records and roots listed in $((($(date +%s%N) - t) / 1000000)) ms"
}
PID=$(scripts/load-server.sh "$D" "$PORT" "KUNAI_KUBO_API=$RPC" KUNAI_KUBO_OFFLINE=true KUNAI_REPUBLISH_SECS=86400)
T0=$(date +%s) LAST=
echo "queue: $PINS pins, $((PINS * VERSIONS)) versions"
while :; do
  ms=$(date +%s%N); H=$(health); ms=$((($(date +%s%N) - ms) / 1000000)); el=$(($(date +%s) - T0))
  n=$(echo "$H" | field kubo_queue.depth)
  [ "$((el / 60))" = "$LAST" ] || { LAST=$((el / 60)); echo "  ${el} s: $n waiting; healthz $ms ms; server $(awk '/VmHWM/{print int($2/1024)}' /proc/"$PID"/status) MiB; kubo $(memory)"; [ $((LAST % 5)) != 4 ] || pinned; }
  [ "$n" != 0 ] || break
  [ "$el" -lt "$LIMIT" ] || { echo "  not empty after $LIMIT s"; break; }
  [ -z "${LOADED:-}" ] && { LOADED=1; target/release/kunai-load --base "http://127.0.0.1:$PORT" --pid "$PID" --mix publish=1 --clients 8 --secs 6 --pins 10; }
  sleep 1
done
echo "queue: emptied to $n in $(($(date +%s) - T0)) s"
pinned
echo "disk: store $(du -sm "$D/store" | cut -f1) MiB, index $(du -m "$D/kunai.db" | cut -f1) MiB, kubo $(docker exec "$KUNAI_KUBO_CONTAINER" du -sm /data/ipfs | cut -f1) MiB"
kill "$PID"; wait "$PID" 2>/dev/null || true
if [ "$n" = 0 ]; then
  # A cycle starts a minute after the server does.
  python3 - "$D/kunai.db" <<'P'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1]); c.execute("DELETE FROM meta WHERE key = 'republish_last_cycle'"); c.commit()
P
  PID=$(scripts/load-server.sh "$D" "$PORT" "KUNAI_KUBO_API=$RPC" KUNAI_KUBO_OFFLINE=true KUNAI_REPUBLISH_SECS=86400)
  for _ in $(seq 3600); do R=$(python3 -c 'import sqlite3,sys
r=sqlite3.connect(sys.argv[1]).execute("SELECT value FROM meta WHERE key = ?",("republish_last_cycle",)).fetchone(); print(r[0] if r else "")' "$D/kunai.db"); [ -z "$R" ] || break; sleep 1; done
  echo "republish cycle: $R; server $(awk '/VmHWM/{print int($2/1024)}' /proc/"$PID"/status) MiB; kubo $(memory)"
fi
