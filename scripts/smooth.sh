#!/usr/bin/env bash
# The web app does not flicker, and moves quietly: every page is looked at frame by frame
# while it loads, with the processor slowed down, and every kind of motion is set off.
#
# Usage: scripts/smooth.sh [looks|motion]...   (both)
# KUNAI_SMOOTH_ONLY, KUNAI_SMOOTH_RUNS and KUNAI_SMOOTH_OUT: tests/browser/smooth.cjs
# The machine should have nothing else to do: these take times.
set -euo pipefail
cd "$(dirname "$0")/.."
PORT=${KUNAI_BROWSER_PORT:-8091}
[ $# -gt 0 ] || set -- looks motion
WORK=$(mktemp -d)
SERVERS=()
finish() {
  for p in ${SERVERS[@]+"${SERVERS[@]}"}; do kill "$p" 2>/dev/null || true; done
  rm -rf "$WORK"
}
trap finish EXIT
cargo build -q -p kunai-server -p kunai-cli
export KUNAI_CALENDARS=off NODE_PATH=${NODE_PATH:-$(npm root -g)}
export GIT_REMOTE_KUNAI_DIR=$PWD/target/debug KUNAI_CLI=$PWD/target/debug/kunai

# serve <port>: with room for one address to do what many people do
serve() {
  KUNAI_RATE_IP_BURST=100000 KUNAI_RATE_PIN_BURST=100000 KUNAI_RATE_LINK_BURST=100000 KUNAI_DATA=$WORK/$1 KUNAI_BIND=127.0.0.1:$1 KUNAI_PUBLIC_URL=http://localhost:$1 RUST_LOG=warn \
    target/debug/kunai-server serve > "$WORK/$1.log" 2>&1 & SERVERS+=($!)
  for _ in $(seq 50); do curl -sf "http://127.0.0.1:$1/healthz" >/dev/null && return; sleep 0.2; done
  cat "$WORK/$1.log" >&2; return 1
}
for what; do
  case $what in
    looks) serve "$PORT"
      for t in smooth pieces; do KUNAI_CONFIG_DIR=$WORK/cli1 node tests/browser/$t.cjs "http://localhost:$PORT"; done ;;
    motion) serve $((PORT + 1))
      KUNAI_CONFIG_DIR=$WORK/cli2 node tests/browser/motion.cjs "http://localhost:$((PORT + 1))" ;;
    *) echo "usage: $0 [looks|motion]..." >&2; exit 2 ;;
  esac
done
