#!/bin/sh
# Starts Kubo on the Machine's disk (containers.json). Without the disk it does not start.
set -eu
# Here and not in containers.json: on Fly the image's own IPFS_PATH, /data/ipfs, won over
# a setting there. It is a volume of the image, which could hide the disk.
export IPFS_PATH=/data/kubo
# Kubo reports its use to its makers unless told not to.
export IPFS_TELEMETRY=off
grep -q ' /data ' /proc/mounts || { echo "kubo: /data is not a disk, so nothing would last: not starting"; sleep 10; exit 1; }
mkdir -p "$IPFS_PATH"
chown ipfs "$IPFS_PATH"
exec /sbin/tini -- /usr/local/bin/start_ipfs daemon --migrate=true --agent-version-suffix=docker
