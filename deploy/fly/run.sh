#!/bin/sh
# kunai-server on Fly.io (containers.json), as its own user and with kunai.env.
#   run.sh serve                         what the container runs, with a nightly backup
#   run.sh plan set <account> free       any other command, from `fly ssh console`
set -eu
# Kubo has made its directory by now. Seeing it says that this is the one disk.
if ! grep -q ' /data ' /proc/mounts || [ ! -f /data/kubo/config ]; then
  echo "kunai: /data is not the Machine's disk, so pins would be lost: not starting"
  sleep 10
  exit 1
fi
set -a
. /etc/kunai/kunai.env
set +a
if [ "$KUNAI_BLOCKSTORE" = s3 ] && { [ -z "${AWS_ACCESS_KEY_ID:-}" ] || [ -z "${AWS_SECRET_ACCESS_KEY:-}" ]; }; then
  echo "kunai: ERROR no key for the bucket: is it in fly secrets, and named in containers.json? Not starting"
  sleep 10
  exit 1
fi
mkdir -p "$KUNAI_DATA"
chown kunai "$KUNAI_DATA"
kunai() { setpriv --reuid="$(id -u kunai)" --regid="$(id -g kunai)" --clear-groups kunai-server "$@"; }

# Once a day, also after restarts: the time of the last good one is on the disk.
backups() {
  while sleep 600; do
    [ -z "$(find /data/backup-ok -mmin -1430 2>/dev/null)" ] || continue
    if kunai backup "$KUNAI_BACKUP_TO"; then
      touch /data/backup-ok
    else
      echo "kunai: ERROR the backup failed; the next try is in an hour"
      sleep 3000
    fi
  done
}
if [ "$1" = serve ]; then
  # To restore a backup, nothing else may have the index open (docs/operations/fly.md).
  if [ -n "${KUNAI_PAUSE:-}" ]; then
    echo "kunai: KUNAI_PAUSE is set: not serving"
    exec sleep infinity
  fi
  if [ -n "${KUNAI_BACKUP_TO:-}" ]; then backups & else echo "kunai: ERROR KUNAI_BACKUP_TO is not set: there are no backups"; fi
fi
exec setpriv --reuid="$(id -u kunai)" --regid="$(id -g kunai)" --clear-groups kunai-server "$@"
