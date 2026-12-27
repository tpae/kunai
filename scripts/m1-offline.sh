#!/usr/bin/env bash
# Milestone 1, offline: everything the exit test proves, against a Kubo node
# in Docker with no network. No kunai server is involved at any point.
#   1. kunai-core's test vectors (independent Python reference).
#   2. kunai-core builds for wasm32.
#   3. CID parity, canonical DAG-CBOR and IPNS acceptance against Kubo.
#   4. A pin of three versions published straight to Kubo, then fetched,
#      verified and decrypted with its owner's seed through Kubo's gateway.
#      Another seed opens none of it, and no block holds readable text.
# KUNAI_KUBO_CONTAINER, KUNAI_KUBO_RPC_PORT and KUNAI_KUBO_GW_PORT move Kubo.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo test -p kunai-core --quiet
cargo build -p kunai-core --target wasm32-unknown-unknown --quiet
cargo build -p kunai-tools --bin kunai-exit-test --quiet
scripts/kubo-offline.sh start
trap 'scripts/kubo-offline.sh stop' EXIT
RPC=http://127.0.0.1:${KUNAI_KUBO_RPC_PORT:-5001}
T=target/debug/kunai-exit-test
STATE=$(mktemp)
$T interop --kubo "$RPC"
$T publish --kubo "$RPC" --offline --out "$STATE"
$T fetch --gateway "http://127.0.0.1:${KUNAI_KUBO_GW_PORT:-8088}" --state "$STATE"
rm -f "$STATE"
echo "milestone 1 offline: all checks passed"
