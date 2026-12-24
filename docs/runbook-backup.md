# Runbook: back up

What a backup holds and why: [self-hosting.md](self-hosting.md#backups).

**Every night**, from cron or a timer, with somebody told when it does not end with 0:

```bash
scripts/backup.sh s3://my-backups/kunai || echo "kunai backup failed" | mail -s kunai <you>
```

- Not on the same disk, and not with the same credentials as the block store. Turn on
  object versioning or a lock, so that whoever takes the server cannot delete the backup.
- `--keep 7` is the default. What you remove from the instance stays in the backup that long.
- Keep the output of `kunai-server removals` next to it. It is the only thing that tells you, after
  a disaster, which removals to make again.

**It failed?**

| It says | Do |
| --- | --- |
| Blocks are not in the store | `kunai-server fsck`, then look for the block in an older backup: `restore` puts back what is missing |
| The disk or bucket is full, or refuses | Fix that and run it again. What was copied is not copied twice, and the earlier backup is still good |
| The stored data is of an older version | A new version's command ran against the old server. Finish the [upgrade](runbook-upgrade.md) first |

**Every quarter**, restore one on another machine and open a pin of your own there. A backup that
was never restored is a guess.
