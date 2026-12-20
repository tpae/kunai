#!/usr/bin/env bash
# Milestone 2: measure outside IPNS resolution over a week.
# Run on a server with a public IP and an ONLINE Kubo node (swarm port 4001
# open on TCP and UDP). See scripts/README.md.
#
#   scripts/ipns-measure.sh setup      # create and publish 5 test pins
#   scripts/ipns-measure.sh run        # one week of probing (run under tmux/systemd)
#   scripts/ipns-measure.sh summary    # print the results (add --json for JSON)
#
# Environment (all optional):
#   KUNAI_KUBO_API       publishing Kubo RPC (default http://127.0.0.1:5001)
#   KUNAI_MEASURE_DIR    where state.json and probes.csv go (default ipns-measure)
#   KUNAI_PINS           test pins to create (default 5)
#   KUNAI_INTERVAL       seconds between regular probe rounds (default 900)
#   KUNAI_DURATION       total seconds (default 604800, one week)
#   KUNAI_UPDATE         seconds between new versions (default 86400)
#   KUNAI_REPUBLISH      seconds between re-puts of the same record (default 43200)
#   KUNAI_FOLLOWUPS      seconds after an update to probe again (default 10,30,60,120,300,600,1800)
#   KUNAI_GATEWAYS       space-separated gateways (default ipfs.io, dweb.link, trustless-gateway.link)
#   KUNAI_DELEGATED      space-separated delegated routing endpoints (default delegated-ipfs.dev)
#   KUNAI_RESOLVER_KUBO  RPC of a second Kubo node on another network
#   KUNAI_OFFLINE=1      only for testing against an offline Kubo
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -p kunai-tools --bin kunai-ipns-measure --quiet
T=$PWD/target/release/kunai-ipns-measure
KUBO=${KUNAI_KUBO_API:-http://127.0.0.1:5001}
DIR=${KUNAI_MEASURE_DIR:-ipns-measure}
mkdir -p "$DIR"
OFF=()
[ "${KUNAI_OFFLINE:-}" = 1 ] && OFF=(--offline)
case "${1:-}" in
  setup) "$T" setup --kubo "$KUBO" --pins "${KUNAI_PINS:-5}" --state "$DIR/state.json" ${OFF[@]+"${OFF[@]}"} ;;
  run)
    ARGS=(--kubo "$KUBO" --state "$DIR/state.json" --csv "$DIR/probes.csv"
      --interval "${KUNAI_INTERVAL:-900}" --duration "${KUNAI_DURATION:-604800}"
      --update "${KUNAI_UPDATE:-86400}" --republish "${KUNAI_REPUBLISH:-43200}"
      --followups "${KUNAI_FOLLOWUPS:-10,30,60,120,300,600,1800}")
    for g in ${KUNAI_GATEWAYS:-https://ipfs.io https://dweb.link https://trustless-gateway.link}; do ARGS+=(--gateway "$g"); done
    for d in ${KUNAI_DELEGATED:-https://delegated-ipfs.dev}; do ARGS+=(--delegated "$d"); done
    # A second Kubo node on a different network gives the "any IPFS client" view.
    [ -n "${KUNAI_RESOLVER_KUBO:-}" ] && ARGS+=(--resolver-kubo "$KUNAI_RESOLVER_KUBO")
    "$T" run "${ARGS[@]}" ${OFF[@]+"${OFF[@]}"}
    ;;
  summary) shift; "$T" summary --csv "$DIR/probes.csv" "$@" ;;
  *) echo "usage: $0 setup | run | summary [--json]" >&2; exit 2 ;;
esac
