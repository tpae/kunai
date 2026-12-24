#!/usr/bin/env bash
# Start a release kunai-server for a load test, with every limit out of the way.
#   scripts/load-server.sh <data directory> <port> [environment settings...]
# Prints its process ID. Its log is <data directory>.log, its operator address
# is on port + 1.
set -euo pipefail
cd "$(dirname "$0")/.."
DATA=$1 PORT=$2; shift 2
mkdir -p "$DATA"
cat > "$DATA/plans.toml" <<EOF
default = "load"
[plans.load]
file_size = "1 TiB"
files_per_version = 1000000000
bytes_per_version = "1000 TiB"
live_bytes_per_pin = "1000 TiB"
live_bytes_per_account = "1000 TiB"
upload_burst = "1000 TiB"
upload_per_hour = "1000 TiB"
grants_per_pin = 1000000000
[unclaimed]
pins_per_address_per_day = "unlimited"
bytes_per_address_per_day = "unlimited"
total_bytes = "unlimited"
unopened_days = "unlimited"
accounts_per_address_per_day = "unlimited"
EOF
RATES=()
for w in IP PIN; do for k in BURST PER_MIN BYTES_BURST BYTES_PER_MIN; do RATES+=("KUNAI_RATE_${w}_$k=1000000000000"); done; done
for k in IP_UPLOAD_BURST IP_UPLOAD_PER_HOUR LINK_BURST LINK_PER_MIN LINK_MISS_BURST LINK_MISS_PER_MIN; do RATES+=("KUNAI_RATE_$k=1000000000000"); done
env "${RATES[@]}" KUNAI_DATA="$DATA" KUNAI_PLANS="$DATA/plans.toml" KUNAI_BIND="127.0.0.1:$PORT" KUNAI_OPERATOR_BIND="127.0.0.1:$((PORT + 1))" \
  KUNAI_PUBLIC_URL="http://127.0.0.1:$PORT" KUNAI_MAX_CONNECTIONS=4096 KUNAI_MAX_CONNECTIONS_PER_IP=4096 KUNAI_DISK_HIGH_WATER_PCT=99 RUST_LOG=warn "$@" \
  target/release/kunai-server serve > "$DATA.log" 2>&1 &
PID=$!
for _ in $(seq 600); do
  curl -sf "http://127.0.0.1:$PORT/healthz" > /dev/null && { echo $PID; exit; }
  kill -0 $PID 2>/dev/null || break
  sleep 0.1
done
cat "$DATA.log" >&2; exit 1
