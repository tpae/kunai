#!/usr/bin/env bash
# Run the browser tests (headless Chromium via Playwright), each against a
# fresh kunai-server of its own, a few at a time.
#
#   scripts/browser-test.sh                  every test
#   scripts/browser-test.sh tests/browser/m5-web.cjs "tests/browser/s5-screens.cjs light"
#
# KUNAI_BROWSER_JOBS (3) says how many run at once, KUNAI_BROWSER_PORT (8091)
# where their ports start, KUNAI_SCREENS where s5-screens.cjs saves pictures.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
export GIT_REMOTE_KUNAI_DIR=$PWD/target/debug KUNAI_CLI=$PWD/target/debug/kunai NODE_PATH=${NODE_PATH:-$(npm root -g)} WORK
TESTS=("$@")
if [ ${#TESTS[@]} -eq 0 ]; then
  for t in tests/browser/*.cjs; do
    case $t in
      */lib.cjs | */recorder.cjs | */s5-memory.cjs) ;; # memory is measured on its own, below
      */s17-smooth.cjs | */s17-pieces.cjs | */s17-times.cjs | */s17-motion.cjs) ;; # they take times: scripts/smooth.sh
      */s5-screens.cjs | */s11-ways.cjs | */s11-work.cjs) TESTS+=("$t dark" "$t light") ;;
      *) TESTS+=("$t") ;;
    esac
  done
  ALONE=tests/browser/s5-memory.cjs
fi

# one <port> <test and its arguments>
one() {
  local port=$1 file arg dir=$WORK/$1 server status=0
  read -r file arg <<< "$2"
  mkdir "$dir"
  # The block address of this one is another origin (the same server by its
  # number), and a link's address reads out little.
  case $file in */s8-*) printf 'default = "any"\n[plans.any]\n' > "$dir/plans.toml"
    export KUNAI_PLANS=$dir/plans.toml KUNAI_BLOCK_URL=http://127.0.0.1:$port KUNAI_LINK_MAX_BYTES=2097152 ;; esac
  # A policy of its own, and the server's directory for the operator's commands.
  case $file in */s9-*) export KUNAI_TEST_DATA=$dir/data ;; esac
  # One owner pushes, makes links and re-keys one pin within seconds here.
  # Proof of work before a pin without an account.
  case $file in */s11-work*) export KUNAI_WORK_BITS=20 ;; esac
  case $file in */s10-* | */s13-* | */s5-screens*) export KUNAI_RATE_PIN_BURST=1000 ;; esac
  # Two calendars and two sources of block headers, which the test runs itself.
  case $file in */s14-stamp*) export KUNAI_TEST_SKY=$((port * 4 % 20000 + 20000)) KUNAI_STAMP_PAUSE_SECS=1
    export KUNAI_CALENDARS=http://127.0.0.1:$KUNAI_TEST_SKY,http://127.0.0.1:$((KUNAI_TEST_SKY + 1))
    export KUNAI_BITCOIN_SOURCES=http://127.0.0.1:$((KUNAI_TEST_SKY + 2)),http://127.0.0.1:$((KUNAI_TEST_SKY + 3)) ;; esac
  # Everybody in a test comes from one address, which no real instance sees.
  KUNAI_RATE_IP_BURST=1000 KUNAI_DATA=$dir/data KUNAI_BIND=127.0.0.1:$port KUNAI_PUBLIC_URL=http://localhost:$port RUST_LOG=warn \
    target/debug/kunai-server serve > "$dir/server" 2>&1 & server=$!
  for _ in $(seq 50); do curl -sf "http://127.0.0.1:$port/healthz" >/dev/null && break; sleep 0.2; done
  KUNAI_CONFIG_DIR=$dir/cli node "$file" "http://localhost:$port" ${arg:+"$arg"} > "$dir/out" 2>&1 || status=$?
  kill "$server"; wait "$server" 2>/dev/null || true
  { echo "== $2"; cat "$dir/out"; [ $status = 0 ] || { echo "FAILED: $2 (exit $status)"; tail -5 "$dir/server"; }; } > "$dir/all"
  cat "$dir/all"
  rm -rf "$dir"
  return $status
}
export -f one
PORT=${KUNAI_BROWSER_PORT:-8091}
for i in "${!TESTS[@]}"; do printf '%s\0%s\0' $((PORT + i)) "${TESTS[$i]}"; done |
  xargs -0 -n 2 -P "${KUNAI_BROWSER_JOBS:-3}" bash -c 'set -uo pipefail; one "$@"' _ || { echo "browser tests: something failed" >&2; exit 1; }
if [ -n "${ALONE:-}" ]; then one "$PORT" "$ALONE"; fi
