#!/usr/bin/env bash
# What a large index costs: one of <blocks> made-up held blocks, and a server
# with real clients on top of it (docs/performance.md).
#   scripts/load-index.sh <blocks> [port] [file for JSON lines]
# 50,000,000 blocks need 25 GB of disk, and 10 GB more for a while.
set -euo pipefail
cd "$(dirname "$0")/.."
N=${1:?usage: $0 <blocks> [port] [json file]} PORT=${2:-8320} JSON=${3:-/dev/null}
cargo build --quiet --release -p kunai-server -p kunai-tools
D=${KUNAI_LOAD_DIR:-$(mktemp -d)}/index-$N; mkdir -p "$D"
trap 'kill ${PID:-} 2>/dev/null || true; rm -rf "$D" "$D.log"' EXIT
KUNAI_DATA=$D RUST_LOG=error target/release/kunai-server removals >/dev/null
target/release/kunai-synth held "$D" "$N"
echo "index of $N held blocks: $(du -m "$D/kunai.db" | cut -f1) MiB"
sync; echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || true
ms() { local t; t=$(date +%s%N); "$@" > /dev/null; echo $((($(date +%s%N) - t) / 1000000)); }
T=$(date +%s%N); PID=$(scripts/load-server.sh "$D" "$PORT"); echo "start: $((($(date +%s%N) - T) / 1000000)) ms"
echo "operator healthz, first and again: $(ms curl -sf "http://127.0.0.1:$((PORT + 1))/healthz") ms, $(ms curl -sf "http://127.0.0.1:$((PORT + 1))/healthz") ms"
for m in publish=1 link=1 info=1 unpin=1 link=60,block=20,publish=8,update=5,info=2,share=3,unpin=2; do
  target/release/kunai-load --base "http://127.0.0.1:$PORT" --pid "$PID" --mix $m --clients 1,32 --secs 6 --pins 100 --json "$JSON" --label "held=$N" | grep -vE "clients"
done
kill "$PID"; wait "$PID" 2>/dev/null || true
