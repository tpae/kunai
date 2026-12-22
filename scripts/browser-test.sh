#!/usr/bin/env bash
# Run the browser tests (headless Chromium via Playwright) against a fresh
# kunai-server. Usage: scripts/browser-test.sh [test file ...]
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
WORK=$(mktemp -d)
PORT=${KUNAI_BROWSER_PORT:-8091}
# Everybody in these tests comes from one address, which no real instance sees.
KUNAI_RATE_IP_BURST=1000 KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://localhost:$PORT RUST_LOG=warn \
  target/debug/kunai-server serve & SERVER=$!
trap 'kill $SERVER 2>/dev/null; rm -rf "$WORK"' EXIT
for _ in $(seq 50); do curl -sf "http://127.0.0.1:$PORT/healthz" >/dev/null && break; sleep 0.2; done
export GIT_REMOTE_KUNAI_DIR=$PWD/target/debug KUNAI_CLI=$PWD/target/debug/kunai KUNAI_CONFIG_DIR=$WORK/cli NODE_PATH=${NODE_PATH:-$(npm root -g)}
TESTS=("$@")
[ ${#TESTS[@]} -eq 0 ] && TESTS=(tests/browser/*.cjs)
for t in "${TESTS[@]}"; do
  echo "== $t"
  node "$t" "http://localhost:$PORT"
done
