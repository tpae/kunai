#!/usr/bin/env bash
# Milestone 2: measure outside IPNS resolution over a week.
# Run on a server with a public IP and an ONLINE Kubo node (swarm port 4001
# open on TCP and UDP). See scripts/README.md.
#
#   scripts/ipns-measure.sh setup      # create and publish 5 test pins
#   scripts/ipns-measure.sh run        # one week of probing (run under tmux/systemd)
#   scripts/ipns-measure.sh summary    # print the results
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -p kunai-tools --quiet
T=target/release/kunai-ipns-measure
KUBO=${KUNAI_KUBO_API:-http://127.0.0.1:5001}
DIR=${KUNAI_MEASURE_DIR:-ipns-measure}
mkdir -p "$DIR"
case "${1:-}" in
  setup) $T setup --kubo "$KUBO" --pins "${KUNAI_PINS:-5}" --state "$DIR/state.json" ;;
  run)
    EXTRA=()
    # A second Kubo node on a different network gives the "any IPFS client" view.
    if [ -n "${KUNAI_RESOLVER_KUBO:-}" ]; then EXTRA+=(--resolver-kubo "$KUNAI_RESOLVER_KUBO"); fi
    $T run --kubo "$KUBO" --state "$DIR/state.json" --csv "$DIR/probes.csv" \
      --interval "${KUNAI_INTERVAL:-900}" --duration "${KUNAI_DURATION:-604800}" "${EXTRA[@]}"
    ;;
  summary) $T summary --csv "$DIR/probes.csv" ;;
  *) echo "usage: $0 setup | run | summary" >&2; exit 2 ;;
esac
