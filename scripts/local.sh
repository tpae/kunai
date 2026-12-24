#!/usr/bin/env bash
# Run the whole site on this computer: kunai with its own IPFS node, in Docker.
#
#   scripts/local.sh          build and start; http://localhost:8080
#   scripts/local.sh status   health, and how the IPFS node is connected
#   scripts/local.sh stop     stop; pins and settings are kept
#
# The IPFS node is online: what you pin is announced to the public IPFS
# network, where anyone who knows a CID can fetch it (private pins are
# ciphertext there), and other nodes see this computer's IP address.
# Settings are in deploy/.env, which is written the first time and never
# replaced.
set -euo pipefail
cd "$(dirname "$0")/.."
DC=(docker compose -f deploy/compose.yaml)
if [ ! -e deploy/.env ]; then
  cat > deploy/.env <<ENV
# Settings of the local instance (scripts/local.sh). All of them: deploy/env.example.
KUNAI_PUBLIC_URL=http://localhost:8080
KUNAI_BLOCKSTORE=local
# Shown on the CLI page: install from this checkout.
KUNAI_INSTALL_COMMAND=cargo install --path crates/kunai-cli --locked
RUST_LOG=info
ENV
  echo "wrote deploy/.env"
fi
URL=$(sed -n 's/^KUNAI_PUBLIC_URL=//p' deploy/.env)

status() {
  curl -sf -m 5 "$URL/healthz" >/dev/null || { echo "kunai does not answer at $URL; see: ${DC[*]} logs" >&2; exit 1; }
  echo "kunai: $URL"
  local ipfs=("${DC[@]}" exec -T kubo ipfs --api=/ip4/127.0.0.1/tcp/5001) reach
  echo "IPFS:  $("${ipfs[@]}" swarm peers | wc -l | tr -d ' ') peers"
  reach=$("${ipfs[@]}" swarm addrs autonat 2>/dev/null | sed -n 's/^ *Reachability: *//p' | head -1)
  case $reach in
    Public) echo "       other nodes can reach this one directly" ;;
    Private) echo "       behind a router: others reach this node only through relays, so some gateways will not"
      echo "       get your pins. Forward port 4001 (TCP and UDP) to this computer to change that" ;;
    *) echo "       reachability not known yet; ask again in a minute" ;;
  esac
}

case "${1:-start}" in
  start)
    docker info >/dev/null 2>&1 || { echo "Docker is not running" >&2; exit 1; }
    scripts/docker-build.sh
    "${DC[@]}" up -d --no-build --wait --wait-timeout 120
    status
    ;;
  status) status ;;
  stop) "${DC[@]}" stop ;;
  *) echo "usage: $0 [start|status|stop]" >&2; exit 2 ;;
esac
