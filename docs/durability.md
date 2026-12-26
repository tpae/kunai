# What is on the disk when kunai says "done"

An audit of every write that has to last (session 11), and what a power cut can
still lose. `crates/kunai-server/tests/durable.rs` records the server's system
calls and checks the order for a publish, an unpin and a restore. **Power was
never cut**: that needs a real machine, and a disk that tells the truth about its
own cache.

## The rules

1. Bytes, flush of the file, rename, flush of the folder. A name on the disk is
   the name of a whole file.
2. The store before the index: a block that the index names is on the disk first.
   For a removal: the note of it, then the index, then the blocks.
3. The client hears of it last.

## Every durable write

| What | How | Order |
| --- | --- | --- |
| Index (`kunai.db`) | SQLite, write-ahead log. A commit is written to the log; whoever wrote it lets the next one write and waits until the log was flushed (`fdatasync`) after their commit. One flush serves all who wait (`db::Writing`, D319). Publishes and removals that come together are one transaction, each in a savepoint of its own; the thread that flushes answers all of them after the flush (`batch`, D329). While the index is opened and migrated, `synchronous = FULL` | Commit, flush, answer |
| Blocks, IPNS records, notes of removals, `meta/layout` (local store) | A file under another name, `fsync`, rename, `fsync` of the folder: files up to 64 KiB in groups by kunai (`together`, D320), larger ones by `object_store` (`KUNAI_STORE_FSYNC`, on). In a group every file is still flushed itself, by several threads at once; the folder is flushed once for all. A publish's record gets its name after the folder with its blocks was flushed (D328) | Before the commit that names them; the IPNS record before the answer |
| The same in a bucket | The store's answer to the PUT. What that promises is the store's to say (S3 and R2: durable) | As above |
| A pack of small blocks | A row that names it, the object as above, then its blocks' rows in one commit | Before the commit that names the blocks, and the answer. A kill in between leaves an object that nothing uses, deleted after an hour |
| Packs that a restore writes | A file `restoring` in `KUNAI_DATA` first, gone when the restore has ended. The next start of the server finds it after a kill, and takes packs that its index does not know into it: what is removed later is then removed from them too | Before the first block |
| A pack written again without removed blocks | The new object, then one commit that moves the rows, then the old one is deleted | At every step each block's row names an object that is there |
| Deleted blocks and records (local store) | `unlink`, `fsync` of the folder. **The flush was missing**: after a power cut a deleted block could be back while the index had forgotten that it was to go. Fixed | Before the queue's row goes; before an unpin is answered |
| Backup | Blocks as above, the snapshot of the index last | A run cut short leaves the backup before it |
| Restore | The new index is written beside the old one, flushed and renamed. **Two flushes and a step were missing**: the old index's log was deleted before what it held was in the index, and nothing kept that log from coming back beside the new index, where SQLite would have played it in. Fixed | Old log into the old index, log deleted, folder flushed, rename, folder flushed |
| `inspect --to` (a copy kept as evidence) | **Was not flushed**, and is often followed by a removal. Fixed | Before the command ends |
| Kubo's queue, purges, removals under way | Rows in the index, in the transaction that made them necessary | Gone only after the other side said yes |
| The CLI's key, account file and config | New file, `fsync`, rename, `fsync` of the folder. **The last flush was missing for files that are replaced**. Fixed | Before the command says what it did |

Not durable on purpose: the CLI's cache, resumable uploads and downloads,
`history` hints, files that `kunai get` writes, metrics, rate limits, and lock files.

**Seen before it is on the disk.** Between a commit and its flush, a few milliseconds, another request can read what
was committed: somebody may see a version that a power cut then takes back. Whoever wrote it was not told that
it is stored. Requests that change something, or say what is stored (`have`, a publish sent twice), wait for the flush of
everything they saw. Work that follows from the index, such as deleting a block, waits for it too. The log is written
in order, so a commit on the disk never lacks an earlier one. If a flush of the log fails, the server ends at once: nobody can say what is on the disk then, and the next start reads it.

## What a power cut can still lose

- **Nothing a client was told is done**, on a disk that keeps what it said it had
  flushed. Consumer SSDs without power-loss protection sometimes do not; neither
  do virtual disks set to ignore flushes (QEMU `cache=unsafe`). Nothing in kunai
  can see that.
- What was under way: a publish that got no answer may be there or not. The CLI
  sends it again, which is safe. Blocks that no index names can be left:
  `fsck --repair` removes them.
- With `KUNAI_STORE_FSYNC=false`: blocks of the last half minute, which the index
  names. `fsck` finds them, and only a backup or the author has the content.
- A disk that is *gone* is another matter: [backups and the replica](self-hosting.md#backups).

## When the store does not answer

A read or write in a bucket ends within `KUNAI_STORE_TIMEOUT_SECS` (10), with up
to two retries in that time. After three failures in a row, requests that need the
store get 503 `store_unavailable` with `Retry-After` at once, without asking it;
kunai looks once a second and goes on by itself. `kunai_store_answers` is 0
meanwhile. Reads and writes are counted apart, so a full store still serves readers.
Pages, and answers that come from the index alone, go on. `tests/stall.rs` runs
this with a store that hangs, breaks off in the middle, or refuses.

Kubo has a limit for every call (5 s to connect, `KUNAI_KUBO_WRITE_TIMEOUT_SECS` for
a write, 2 s for a health check). No request waits for it: what it should do is in a
queue, tried again after 1 s, then less and less often, up to a minute apart (ten for IPNS records), for as
long as it takes. That queue has no last attempt on purpose: a record that was given
up would stay on the network after its pin was removed.

A **local disk** that hangs is not covered. The index is on it too, and the kernel
gives no way to give up on it. `/healthz` stops answering then, and `KunaiDown` fires.
