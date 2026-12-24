#!/usr/bin/env bash
# Restore a backup that scripts/backup.sh made (docs/self-hosting.md,
# "Backups", says what comes back and what does not).
#
#   scripts/restore.sh <directory or s3://bucket/prefix> [--force] [--exact] [--keep-grants] [--index <file>]
#
# It stops kunai-server, restores, checks the result, gives Kubo its records
# again and starts the server. If a step fails the server stays stopped.
# KUNAI_COMPOSE and KUNAI_SERVER as in scripts/backup.sh; with KUNAI_SERVER,
# stopping and starting the server is up to you.
set -euo pipefail
cd "$(dirname "$0")/.."
FROM=${1:?usage: $0 <directory or s3://bucket/prefix> [--force] [--exact] [--keep-grants] [--index <file>]}; shift
if [ -n "${KUNAI_SERVER:-}" ]; then
  "$KUNAI_SERVER" restore "$FROM" "$@"
  "$KUNAI_SERVER" fsck
  [ -z "${KUNAI_KUBO_API:-}" ] || "$KUNAI_SERVER" resync-kubo
  exit
fi
read -ra DC <<<"${KUNAI_COMPOSE:-docker compose -f deploy/compose.yaml}"
MOUNT=()
case $FROM in
  s3://*) ;;
  *) MOUNT=(-v "$(cd "$FROM" && pwd):/backup:ro"); FROM=/backup ;;
esac
"${DC[@]}" stop kunai
"${DC[@]}" run --rm --no-deps -T ${MOUNT[@]+"${MOUNT[@]}"} kunai restore "$FROM" "$@"
"${DC[@]}" run --rm --no-deps -T kunai fsck
"${DC[@]}" up -d kubo
"${DC[@]}" run --rm -T kunai resync-kubo
"${DC[@]}" up -d
