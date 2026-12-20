#!/usr/bin/env bash
# Milestone 1, offline: everything the exit test proves, against a Kubo node
# in Docker with no network. No kunai server is involved at any point.
#   1. kunai-core's test vectors (independent Python reference).
#   2. kunai-core builds for wasm32.
#   3. CID parity, canonical DAG-CBOR and IPNS acceptance against Kubo.
#   4. A private pin published straight to Kubo (v1, v2, revoke, v3), then
#      fetched, verified and decrypted through Kubo's gateway.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo test -p kunai-core --quiet
cargo build -p kunai-core --target wasm32-unknown-unknown --quiet
cargo build -p kunai-tools --bin kunai-exit-test --quiet
scripts/kubo-offline.sh start
trap 'scripts/kubo-offline.sh stop' EXIT
T=target/debug/kunai-exit-test
STATE=$(mktemp)
$T interop --kubo http://127.0.0.1:5001
$T publish --kubo http://127.0.0.1:5001 --offline --out "$STATE"
$T fetch --gateway http://127.0.0.1:8088 --state "$STATE"
rm -f "$STATE"
echo "milestone 1 offline: all checks passed"
