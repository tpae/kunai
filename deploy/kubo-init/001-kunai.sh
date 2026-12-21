#!/bin/sh
# Runs on every start of the Kubo container (ipfs/kubo's /container-init.d).
# kunai-server shares this container's network namespace, so Kubo's RPC and
# gateway can listen on 127.0.0.1 only: nothing outside the box reaches them.
set -e
ipfs config Addresses.API /ip4/127.0.0.1/tcp/5001
# 8080 inside this namespace belongs to kunai-server.
ipfs config Addresses.Gateway /ip4/127.0.0.1/tcp/8081
# Announce only what kunai pinned (Kubo 0.39+ uses the sweep provider).
ipfs config Provide.Strategy pinned
# Never fetch unknown content for the gateway; kunai serves only what it pinned.
ipfs config --json Gateway.NoFetch true
