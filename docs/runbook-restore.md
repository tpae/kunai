# Runbook: restore

First decide what is lost, since that decides what comes back.

| Lost | Do | Lost for good |
| --- | --- | --- |
| The box, the block store is a bucket that is still there | `scripts/restore.sh <backup> --force` | Links, keychains, claims and plans made since the backup |
| Everything but the backup | The same, into an empty store | All since the backup. **What was removed since is back** |
| A few blocks (`fsck` names them) | The same as the first | Nothing |
| The index only, and there is no backup | `kunai-server reindex` | Links, keychains, denylist, claims, plans |
| Kubo's data | `kunai-server resync-kubo` | Nothing |

1. If the old server may still be alive, stop it. Two servers on one store destroy blocks.
2. Keep what is left: copy the damaged data aside before anything writes to it.
3. On the new box, do steps 1 to 3 of [deploy](self-hosting.md#put-it-on-the-internet-step-by-step) with the same
   `KUNAI_PUBLIC_URL`. A new address breaks every link and every signed command.
4. `scripts/restore.sh <directory or s3://…> --force`. It ends with `fsck` and starts the server.
5. Remove again what was removed since the backup: compare your copy of the log with
   `kunai-server removals`, and `kunai-server remove <pin> --reason "…"` for each. **Before**
   you open the instance to the public, if anything there was removed for a serious reason.
6. Close it to nobody else, and tell people, in these words or like them:

   > We restored from a backup of <time>. Share links are off: make new ones. What you published
   > after that time is not here: publish it again. What you removed after it is back: remove
   > it again. The command line will say "rollback" for a pin you changed since; if you accept
   > that the newer versions are lost, run it again with `--accept-rollback`.

If the restore follows an attack, do [server compromise](runbook-compromise.md) first.
