#!/usr/bin/env bash
# The web app does not flicker, moves quietly and is as fast as before its
# interface was cut down: docs/smoothness.md says what is measured and how. The code of
# before is built once, in a worktree that is taken away again.
#
# Usage: scripts/smooth.sh [looks|motion|times]...   (all three)
# KUNAI_SMOOTH_BEFORE=<kunai-server>  a program of before that is built already
# KUNAI_SMOOTH_ONLY, KUNAI_SMOOTH_TIMES and KUNAI_SMOOTH_OUT: tests/browser/s17-*.cjs
# The machine should have nothing else to do: these take times.
set -euo pipefail
cd "$(dirname "$0")/.."
OLD=02436723 # the last commit with the sidebar
PORT=${KUNAI_BROWSER_PORT:-8091}
[ $# -gt 0 ] || set -- looks motion times
WORK=$(mktemp -d)
SERVERS=()
finish() {
  for p in ${SERVERS[@]+"${SERVERS[@]}"}; do kill "$p" 2>/dev/null || true; done
  if [ -d "$WORK/before" ]; then git worktree remove --force "$WORK/before"; fi
  rm -rf "$WORK"
}
trap finish EXIT
cargo build -q -p kunai-server -p kunai-cli
export KUNAI_CALENDARS=off NODE_PATH=${NODE_PATH:-$(npm root -g)}
export GIT_REMOTE_KUNAI_DIR=$PWD/target/debug KUNAI_CLI=$PWD/target/debug/kunai

# serve <program> <port>: with room for one address to do what many people do
serve() {
  KUNAI_RATE_IP_BURST=100000 KUNAI_RATE_PIN_BURST=100000 KUNAI_RATE_LINK_BURST=100000 KUNAI_DATA=$WORK/$2 KUNAI_BIND=127.0.0.1:$2 KUNAI_PUBLIC_URL=http://localhost:$2 RUST_LOG=warn \
    "$1" serve > "$WORK/$2.log" 2>&1 & SERVERS+=($!)
  for _ in $(seq 50); do curl -sf "http://127.0.0.1:$2/healthz" >/dev/null && return; sleep 0.2; done
  cat "$WORK/$2.log" >&2; return 1
}
for what; do
  case $what in
    looks) serve target/debug/kunai-server "$PORT"
      for t in s17-smooth s17-pieces; do KUNAI_CONFIG_DIR=$WORK/cli1 node tests/browser/$t.cjs "http://localhost:$PORT"; done ;;
    motion) serve target/debug/kunai-server $((PORT + 1))
      KUNAI_CONFIG_DIR=$WORK/cli2 node tests/browser/s17-motion.cjs "http://localhost:$((PORT + 1))" ;;
    times)
      if [ -z "${KUNAI_SMOOTH_BEFORE:-}" ]; then
        git worktree add -q --detach "$WORK/before" "$OLD"
        cargo build -q -p kunai-server --manifest-path "$WORK/before/Cargo.toml" --target-dir "$WORK/target"
        KUNAI_SMOOTH_BEFORE=$WORK/target/debug/kunai-server
      fi
      serve target/debug/kunai-server $((PORT + 2))
      serve "$KUNAI_SMOOTH_BEFORE" $((PORT + 3))
      KUNAI_SMOOTH_ONLY=${KUNAI_SMOOTH_ONLY:-warm} KUNAI_CONFIG_DIR=$WORK/cli3 \
        node tests/browser/s17-times.cjs "http://localhost:$((PORT + 2))" "http://localhost:$((PORT + 3))" ;;
    *) echo "usage: $0 [looks|motion|times]..." >&2; exit 2 ;;
  esac
done
