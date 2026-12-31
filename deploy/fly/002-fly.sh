#!/bin/sh
# After 001-kunai.sh, on every start of Kubo. TCP alone: on Fly, UDP needs an
# address that Kubo cannot be told to answer from.
set -e
ipfs config --json Addresses.Swarm '["/ip4/0.0.0.0/tcp/4001","/ip6/::/tcp/4001"]'
ipfs config --json Addresses.AppendAnnounce '["/dns/kunai.io/tcp/443/https","/dns/kunai.io/tcp/4001"]'
