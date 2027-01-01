#!/bin/sh
# Runs on every start of the Kubo container (ipfs/kubo's /container-init.d).
# kunai-server shares this container's network namespace, so Kubo's RPC and
# gateway can listen on 127.0.0.1 only: nothing outside the box reaches them.
set -e
ipfs config Addresses.API /ip4/127.0.0.1/tcp/5001
# 8080 inside this namespace belongs to kunai-server.
ipfs config Addresses.Gateway /ip4/127.0.0.1/tcp/8081
# Announce only what kunai pinned: records and tree roots (Kubo 0.39+ uses the
# sweep provider).
ipfs config Provide.Strategy pinned
# Never fetch unknown content for the gateway.
ipfs config --json Gateway.NoFetch true
# This node holds no content. It says so by not speaking Bitswap at all: a
# node that asked it for a content block would wait for an answer that never
# comes, and Kubo 0.43 then does not try the HTTPS address (docs/architecture.md, "Finding a
# pin on the IPFS network").
ipfs config --json Bitswap.ServerEnabled false
ipfs config --json Bitswap.Libp2pEnabled false
# What it announces instead: the block address, where every block is. IPFS
# nodes use HTTPS alone.
url=${KUNAI_BLOCK_URL:-${KUNAI_PUBLIC_URL:-}}
url=${url%/}
case "$url" in
  https://*/* | "") announce= ;;
  https://*)
    host=${url#https://}
    port=443
    case "$host" in *:*) port=${host##*:} host=${host%:*} ;; esac
    announce="/dns/$host/tcp/$port/https"
    ;;
  *) announce= ;;
esac
if [ -n "$announce" ]; then
  ipfs config --json Addresses.AppendAnnounce "[\"$announce\"]"
  echo "kunai: announcing $announce"
else
  ipfs config --json Addresses.AppendAnnounce '[]'
  echo "kunai: no https:// block address (KUNAI_BLOCK_URL or KUNAI_PUBLIC_URL), so other IPFS nodes cannot fetch what is pinned here"
fi
