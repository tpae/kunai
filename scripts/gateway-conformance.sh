#!/usr/bin/env bash
# IPFS's public gateway conformance tests (github.com/ipfs/gateway-conformance)
# that apply to a block address: raw blocks, ranges of them, and IPNS records.
# Needs Go, and the network the first time. With KUNAI_TEST_S3 set
# (scripts/minio.sh) the same tests also run against the store's own public
# address, with no kunai server in the path; there, what a plain store cannot
# say (nosniff, the file name asked for) is the CDN's part and is listed.
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION=${GATEWAY_CONFORMANCE:-011d20bd61c4736e3301d35e8fe388773e492511}   # v0.14
PORT=${KUNAI_CONFORMANCE_PORT:-18093}
WORK=$(mktemp -d)
SERVER=
cleanup() { [ -z "$SERVER" ] || { kill "$SERVER"; wait "$SERVER"; } 2>/dev/null || true; rm -rf "$WORK"; }
trap cleanup EXIT
# The tool runs `go test` on its own source, so it is run from there.
SRC=$(cd "$WORK" && go mod download -json "github.com/ipfs/gateway-conformance@$VERSION" | sed -n 's/^\t"Dir": "\(.*\)",$/\1/p')
[ -d "$SRC" ] || { echo "could not fetch the conformance suite" >&2; exit 1; }
FX=$SRC/fixtures
CAR=$(find "$FX" -name 'gateway-raw-block.car' | head -1)
cargo build -q -p kunai-server --example conformance
target/debug/examples/conformance "$PORT" "$WORK/data" "$CAR" "$FX"/ipns_records/*_v1-v2.ipns-record "$FX"/ipns_records/*_v2.ipns-record >"$WORK/server.log" 2>&1 &
SERVER=$!
for _ in $(seq 100); do curl -sf "http://127.0.0.1:$PORT/healthz" >/dev/null && break; sleep 0.1; done
suite() { # address
  (cd "$SRC" && GATEWAY_URL="$1" go test ./tests -count=1 -specs=-subdomain-gateway \
    -run '^(TestTrustlessRaw|TestTrustlessRawRanges|TestGatewayIPNSRecord)$' -v) >"$WORK/out.log" 2>&1 || true
  grep -qE "^ *--- " "$WORK/out.log" || { tail -30 "$WORK/out.log" "$WORK/server.log"; return 1; }
  grep -E '^    --- (PASS|FAIL|SKIP)' "$WORK/out.log" | sed 's/ ([0-9.]*s)$//; s/%2F/\//g; s/%28/(/g; s/%29/)/g; s/%27/'"'"'/g; s/%3F/?/g; s/^    --- //' | sort
}
echo "== the server"
suite "http://127.0.0.1:$PORT" | tee "$WORK/server.txt"
[ -s "$WORK/server.txt" ] || { cat "$WORK/out.log" "$WORK/server.log" | tail -40; exit 1; }
if [ -n "${KUNAI_TEST_S3:-}" ]; then
  BUCKET=$(awk '/^store/ {print $3}' "$WORK/server.log")
  echo "== the store's own address"
  cp "$WORK/out.log" "$WORK/server-out.log"
  suite "$KUNAI_TEST_S3/$BUCKET" | tee "$WORK/store.txt"
  mv "$WORK/server-out.log" "$WORK/out.log"
  # A plain store ignores ?filename= and does not know X-Ipfs-Roots. IPFS
  # nodes use neither.
  OTHER=$(grep FAIL "$WORK/store.txt" | grep -v 'filename' | grep -v 'returns_expected_caching_headers' || true)
  [ -z "$OTHER" ] || { echo "not expected of the store: $OTHER"; exit 1; }
fi
if grep -q FAIL "$WORK/server.txt"; then grep "Error:" "$WORK/out.log"; exit 1; fi
