#!/usr/bin/env bash
# Make a seed with many pins and measure the panel, the search and the
# list's traffic in the browser and the CLI (docs/performance.md).
#
#   scripts/many-pins.sh [10000]
#
# Fails when a target is missed. KUNAI_MANY_PORT (8191) is where it runs.
set -euo pipefail
cd "$(dirname "$0")/.."
N=${1:-10000} PORT=${KUNAI_MANY_PORT:-8191}
cargo build --quiet --release -p kunai-server -p kunai-cli --bins --example many-pins
WORK=$(mktemp -d)
export WORK KUNAI_CLI=$PWD/target/release/kunai KUNAI_MANY=$PWD/target/release/examples/many-pins NODE_PATH=${NODE_PATH:-$(npm root -g)}
cat > "$WORK/plans.toml" <<'EOF'
default = "free"
[plans.free]
[unclaimed]
pins_per_address_per_day = "unlimited"
bytes_per_address_per_day = "unlimited"
total_bytes = "unlimited"
accounts_per_address_per_day = "unlimited"
EOF
# The limits would be all there was to measure while the pins are made.
KUNAI_RATE_IP_BURST=1e9 KUNAI_RATE_IP_PER_MIN=1e9 KUNAI_RATE_IP_BYTES_BURST=1e12 KUNAI_RATE_IP_BYTES_PER_MIN=1e12 KUNAI_RATE_PIN_BURST=1000 \
  KUNAI_PLANS=$WORK/plans.toml KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$((PORT + 1)) KUNAI_PUBLIC_URL=http://localhost:$PORT RUST_LOG=error \
  target/release/kunai-server serve > "$WORK/server" 2>&1 & SERVER=$!
trap 'kill $SERVER 2>/dev/null; wait $SERVER 2>/dev/null || true; rm -rf "$WORK"' EXIT
for _ in $(seq 50); do curl -sf "http://127.0.0.1:$((PORT + 1))/healthz" > /dev/null && break; sleep 0.2; done
node scripts/bench/many-pins.cjs "http://localhost:$PORT" $((PORT + 1)) "$N"
