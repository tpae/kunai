# Performance

How long kunai takes, what it stores, what one server carries, and how to measure it again.

Everything was measured on one machine with 4 cores and 15 GB of memory that ran client, server and a Kubo node
without a network. The first two tables have a distance put in by a relay that holds every byte back and does not
limit bandwidth; the rest is over loopback. So the numbers show the work each side does, and are a floor for what
somebody far away sees. **Nothing was switched off:** signatures, the CID of every block that arrives, git's IDs,
encryption and the secret scan ran in every number. Only rate and plan limits were raised.

## At a distance

| | 20 ms round trip | 80 ms, blocks in MinIO |
| --- | ---: | ---: |
| First publish of the Go repository (16,818 files) | 5.6 s, blocks in MinIO | 10.7 s |
| `kunai get` of it | 1.3 s | 4.1 s |
| Import of flask's history (5,607 commits) | | 31.8 s |
| Clone of it | 3.6 s (git from a local bare repository: 0.6 s) | 21.1 s |
| A file of 1 GiB, first publish | 6.4 s | 9.0 s, local blocks |

A change of 1 KiB near the start of a file of 1 GiB uploads 1 MB. The start page is ready after 0.2 s at 20 ms and 0.6 s at 80 ms.

**Where the time goes.** A clone spends it on the processor: opening and unpacking blocks, compressing them again for git,
and git's own index. A publish of a small pin waits for the disk: its files, their folder, the record's folder, the index's log.

**Stored.** The Go repository takes 40.9 MB. flask takes 75.5 MB, about 6 times git's own size: git stores the
difference between two versions of a file, and kunai each version of a file, compressed and then encrypted. Large files share
the pieces that did not change.

**Memory.** The CLI takes under 90 MiB for a file of 1 GiB. The server takes about 100 MiB while 1 GiB arrives, and up to
260 MiB while it serves a clone of flask.

## Large files in git

Git cannot share pieces between versions of a file when it receives them. A full clone fetches and writes every version whole:
three versions of a 1 GiB file are 3 GiB over the network and 4.2 GiB on disk. With `--depth 1` it is one version.
Memory does not follow the size of the file (about 120 MiB for a clone).

## What one server carries

Requests a second, and what 95 of 100 waited for at most, with local blocks and `fsync` on:

| | 1 client | 16 clients | 128 clients |
| --- | ---: | ---: | ---: |
| Read by link | 725 (2 ms) | 5,428 (5 ms) | 4,953 (45 ms) |
| Read a block | 4,105 (0 ms) | 18,549 (1 ms) | 19,042 (12 ms) |
| A pin's versions | 7,532 (0 ms) | 13,595 (2 ms) | 12,917 (17 ms) |
| Make a link | 613 (2 ms) | 1,240 (29 ms) | 1,632 (134 ms) |
| Unpin | 84 (8 ms) | 223 (66 ms) | 227 (647 ms) |

Publishes that arrive together share a commit: 64 clients publish 1,886 small pins a second.
Uploads of 1 MB files: 111 a second from one client, 403 from 64, with 97 and 291 MiB of memory.
Beyond `KUNAI_MAX_STREAMS` clients are told to wait.

### What gives out first

1. **One database file with one writer.** Everything that changes something commits to SQLite, one after the other, and waits
   for the disk. More clients add waiting and no work. Reading is not held up by it.
2. **Kubo's share of a version.** Kubo takes about 300 versions a second and one core. In a long burst its queue grows, and what
   waits is not announced on IPFS yet. Nothing is lost, and the instance serves it all the same.
3. **The IPNS republish cycle** on the public network. Offline, 100,000 pins take 28 s. On the DHT a put takes seconds: at 30 s and
   32 at once, 92,000 pins fill a day, and records die after 48 hours. This may be the first limit of a real instance.
   It has not been measured at that size; `scripts/ipns-measure.sh` measures a put.
4. **The disk**, with local blocks.
5. **Memory of uploads**, which settings bound.

### The index by its size

| Blocks held | File | Publishes a second, 1 / 32 clients | Links read, 1 / 32 | Memory |
| ---: | ---: | ---: | ---: | ---: |
| 1 million | 492 MiB | 163 / 663 | 680 / 4,918 | 36–54 MiB |
| 10 million | 4.8 GiB | 123 / 401 | 731 / 4,957 | the same |
| 50 million | 24.1 GiB | 139 / 332 | 537 / 5,071 | the same |

These were made synthetically, and before publishes shared a commit. Reads do not feel the size. Writes halve from 1 to 50
million. What reads the whole index grows with it: `fsck` took 77 s for 1 million blocks, and `backup` copies the file.

### Kubo

| | 100,000 versions of 10,000 pins | 1,000,000 versions of 100,000 pins |
| --- | ---: | ---: |
| Queue emptied in | 311 s, 330 versions a second | 3,502 s, 285 a second |
| Kubo's memory | 347 MiB | 1.7 GiB, 2.4 after a republish |
| Kubo's disk | 490 MiB | 4.6 GiB |
| Block store, index | 914 MiB, 206 MiB | 8.6 GiB, 2.0 GiB |

With a million versions, give Kubo 4 GB. Announcing that many to the public DHT was not measured.

### When to move

Act when the 95th of 100 of `kunai_request_seconds` for `/api/v1/publish` is over 0.25 s, when
`kunai_queue_oldest_seconds{queue="kubo"}` grows for a day, or when an index beyond 25 GB has a backup that no longer ends at night.

| Limit | Next | What would change in the code |
| --- | --- | --- |
| A publish waits for four flushes, one after the other | A faster disk. Then more servers, each with its own pins | Writing index and store at the same time would save flushes, and after a power cut the index could name blocks that are not there |
| Local blocks | S3 or R2, which works today | Nothing. `fsck --read` and `backup` then pay for every request |
| One machine holds the index | Postgres, then several stateless servers | Every SQL statement, and what is in memory: rate limits (`limits.rs`), locks (`locks.rs`, `gc.rs`), counts of streams and connections (`guard.rs`). `serving.lock` keeps two servers apart on purpose |
| Blocks pass through the server on the way in | Uploads straight to the store with signed URLs | `repo.rs` counts and hashes blocks as they arrive; the store would have to do it |
| Kubo, one version after another | Several operations in one call | `kubo_queue.rs` makes `PINS = 4` calls at once; `pin/add` takes many CIDs |
| Republishing on the DHT | Measure first. Then only pins that were opened lately, or a delegated publisher | `state.rs`, `republish_once` |

A second server is not the first step: both would wait for the same writer, and the limits that are in memory would break.

## Many pins

One seed with 10,000 pins, Chromium without a window. "Spread" is after changes all over the list.

| | In order | Spread |
| --- | ---: | ---: |
| Browser: sign-in to a usable panel, with fetching the account pin | 284 ms | 536 ms |
| Browser: uploaded when one pin is added, the pin included | 28.5 kB | 27.8 kB |
| Browser: opening `/pins` again | 105 ms | 218 ms |
| Browser: reading the rest of the list, once, when search is opened | 477 ms, 1.26 MB | 371 ms, 1.11 MB |
| Browser: memory of the page's process | 150 MB | 152 MB |
| CLI: `kunai pins`, all | 178 ms | 175 ms |

Finding all pins from the seed alone (`kunai pins --rebuild`) took 9.3 s.

## Repeating this

Results go to `target/bench/`, which git ignores. [scripts/README.md](../scripts/README.md) lists what each script measures.

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/net-bench.sh my-run
```

takes about 40 minutes and covers the distances above; `python3 scripts/bench/net-table.py my-run --wide` prints the table, and a second
label beside the first compares two runs.

```bash
scripts/bench.sh my-run small medium
```

```bash
python3 -I scripts/bench/tables.py times --labels my-run --repos small,medium
```

One large file, in GiB, with the blocks in MinIO or in a local directory. It fails if a target is missed:

```bash
scripts/big-load.sh 5 s3
```

The large repository needs about 30 GB free: the server refuses new pins when
the disk is nearly full. Against a server somewhere else, pass
`KUNAI_BENCH_ARGS="--instance https://…"`; server CPU, memory and Kubo figures
are then missing, and the instance's own limits apply.

What one server carries: `scripts/load-server.sh`, `load-index.sh`, `load-kubo.sh`, `git-history.sh` and `many-pins.sh`.
