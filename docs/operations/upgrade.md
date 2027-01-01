# Runbook: upgrade

A new kunai-server brings the index and the block store to its versions when it starts, and
an older one refuses them afterwards. So the way back is the backup.

1. Read [CHANGELOG.md](../../CHANGELOG.md) from your version to the new one.
2. Back up, and see it end with 0: `scripts/backup.sh /srv/kunai-before-upgrade`
3. Build the new version next to the running one, keeping the old image:
   ```bash
   docker tag kunai:local kunai:before
   git pull && scripts/docker-build.sh
   ```
4. Ask the new version about the old data. It changes nothing:
   ```bash
   docker compose -f deploy/compose.yaml run --rm --no-deps kunai check
   ```
   It says which index version it found and which it will make.
5. Switch: `docker compose -f deploy/compose.yaml up -d`. Clients see refused
   connections until the migration is done; the log names each step. A migration that is
   killed goes on at the next start.
6. Check: the operator's `/healthz` says `ok`, the log has no `ERROR`,
   `kunai-server fsck` says that nothing disagrees, and an old link still opens.

**Going back.** Without a migration (`check` named one version, not two): start the old
image, `KUNAI_IMAGE=kunai:before docker compose -f deploy/compose.yaml up -d`. With one:
that image refuses the data, and says so. Restore the backup with the old image, and with
the block store as it was:

```bash
KUNAI_IMAGE=kunai:before scripts/restore.sh /srv/kunai-before-upgrade --force
```

The old version refuses a store whose `meta/layout` is newer than it knows. If that has
changed too, restore into an empty store. What was published since the upgrade is then lost.
