# Runbook: remove content

| | `remove` | `deny` | `block` |
| --- | --- | --- | --- |
| For | A pin or version that must go | Also content that must never be put here again | A key that must publish no more |
| Blocks deleted, CDN purged | Yes | Yes | No |
| The address says | Removed by this instance | Removed by this instance | As before |
| Can be undone | No | `allow`, and a restore of its blocks | `unblock` |

1. `kunai-server remove <pin or version CID> --reason "<why, for your own log>"`.
   Remove the pin, not a version, unless one version is the problem: its owner can publish the same again.
   `deny <CID>` as well if you know the content's own CID and it must not return under it. The same
   text in another pin is another ciphertext, so no list finds it.
2. The command deletes from the store, then purges. If it says purges *stay queued*, the CDN did
   not answer. Watch `purge_queue` in the operator's `/healthz` reach 0; until then the
   CDN may serve the sealed blocks.
3. See for yourself: the pin's address and a link to it say *removed by the instance*;
   `https://<block address>/ipfs/<version CID>` is 404 or 410, asked twice from outside.
4. Backups keep it for `--keep` nights. If it must go now, run `scripts/backup.sh <where> --keep 1`,
   which drops the older snapshots and the blocks only they name; delete old object versions in the bucket.
5. What you cannot do: reach IPFS nodes elsewhere that fetched the blocks, or readers who saved
   a copy. Say so when somebody asks for a promise.

`kunai-server removals` is the record: time, by whom, what and why. It only grows; the reason is never shown
to the public, but write it as if a court might read it.
