#!/usr/bin/env bash
# Upload, resume, download and seek in one large file of random bytes, with the
# real binaries, and check the targets of docs/performance.md ("Big files").
#
#   scripts/big-load.sh [GiB] [s3|local]     default: 5 s3
#
# With `s3` the blocks are in MinIO (scripts/minio.sh) and read from its own
# address; with `local` they are in the server's data directory and read from
# the server. Needs about three times the size of the file in free disk space
# and prints JSON. KUNAI_BIG_DIR says where the files go (default: a new
# temporary directory, deleted at the end).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked -q -p kunai-server -p kunai-cli
if [ "${2:-s3}" = s3 ] && ! python3 -c 'import socket; socket.gethostbyname("big.localhost")' 2>/dev/null; then
  echo "big.localhost does not resolve here (systemd-resolved would do it): add \"127.0.0.1 big.localhost\" to /etc/hosts" >&2; exit 1
fi
WORK=${KUNAI_BIG_DIR:-$(mktemp -d)}
mkdir -p "$WORK"
STORE=${2:-s3}
finish() { [ -n "${KUNAI_BIG_DIR:-}" ] || rm -rf "$WORK"; [ "$STORE" != s3 ] || scripts/minio.sh stop; }
trap finish EXIT
if [ "$STORE" = s3 ]; then
  scripts/minio.sh start >&2
  eval "$(scripts/minio.sh env)"
  python3 -I scripts/s3-bucket.py "$KUNAI_TEST_S3" big
fi
python3 -I scripts/bench/big_load.py "$WORK" "${1:-5}" "$STORE"
