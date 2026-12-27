#!/usr/bin/env bash
# Fetch the Litestream that deploy/compose.yaml runs, for the tests, and print
# where it is. It is copied out of the image, which is pinned by digest.
#   KUNAI_LITESTREAM_BIN=$(scripts/litestream.sh)
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
IMAGE=$(sed -n 's/^ *image: \(litestream\/.*\)$/\1/p' deploy/compose.yaml)
V=${IMAGE##*:}
AT=$PWD/target/litestream-${V:0:12}
if [ ! -x "$AT" ]; then
  mkdir -p target
  C=$(docker create "$IMAGE")
  trap 'docker rm "$C" >/dev/null' EXIT
  docker cp -q "$C:/usr/local/bin/litestream" "$AT.new"
  mv "$AT.new" "$AT"
fi
echo "$AT"
