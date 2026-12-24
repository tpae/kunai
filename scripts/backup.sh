#!/usr/bin/env bash
# Back up the index and the block store together (docs/self-hosting.md,
# "Backups"). Safe while the server runs; only new blocks are copied.
#
#   scripts/backup.sh <directory> [--keep <n>]
#   scripts/backup.sh s3://<bucket>/<prefix> [--keep <n>]
#
# It works on the Compose stack of deploy/, with the stack's own settings for
# the block store. Set KUNAI_COMPOSE to another compose command, or
# KUNAI_SERVER to a kunai-server program to use that, with KUNAI_DATA and the
# rest in the environment. It ends with 1 if anything is missing from the
# backup: have your scheduler tell you.
set -euo pipefail
cd "$(dirname "$0")/.."
TO=${1:?usage: $0 <directory or s3://bucket/prefix> [--keep <n>]}; shift
if [ -n "${KUNAI_SERVER:-}" ]; then exec "$KUNAI_SERVER" backup "$TO" "$@"; fi
read -ra DC <<<"${KUNAI_COMPOSE:-docker compose -f deploy/compose.yaml}"
case $TO in
  s3://*) exec "${DC[@]}" run --rm --no-deps -T kunai backup "$TO" "$@" ;;
esac
mkdir -p "$TO"; TO=$(cd "$TO" && pwd)
# The server's user in the container writes there.
"${DC[@]}" run --rm --no-deps -T --user 0 --entrypoint chown -v "$TO:/backup" kunai -R kunai /backup
exec "${DC[@]}" run --rm --no-deps -T -v "$TO:/backup" kunai backup /backup "$@"
