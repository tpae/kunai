#!/usr/bin/env bash
# The real exit test. Run on a server with a public IP and a
# Kubo node that is ONLINE (not --offline) with swarm port 4001 reachable.
#
#   scripts/public-gateway-test.sh publish            # on the server
#   scripts/public-gateway-test.sh fetch [gateway]    # anywhere, default https://ipfs.io
#
# publish writes a pin of three versions straight into the local Kubo node (no
# kunai server) and saves exit-test.json: the pin's ID and the throwaway seed
# made for this run. fetch reads the pin back through a public IPFS gateway as
# its owner, verifies every hash and signature, and decrypts locally.
# Copy exit-test.json to the machine that runs fetch, and delete it after.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --release -p kunai-tools --bin kunai-exit-test --quiet
T=target/release/kunai-exit-test
KUBO=${KUNAI_KUBO_API:-http://127.0.0.1:5001}
case "${1:-}" in
  publish)
    $T publish --kubo "$KUBO" --out exit-test.json
    echo "Kubo now announces the blocks and the IPNS record to the DHT."
    echo "Wait a few minutes, then run: scripts/public-gateway-test.sh fetch https://ipfs.io"
    ;;
  fetch)
    GW=${2:-https://ipfs.io}
    # Retry for up to 30 minutes while DHT providers and IPNS propagate.
    $T fetch --gateway "$GW" --state exit-test.json --wait "${KUNAI_WAIT:-1800}"
    ;;
  *) echo "usage: $0 publish | fetch [gateway-url]" >&2; exit 2 ;;
esac
