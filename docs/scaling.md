# What one server carries, and what comes after it

> The tables below are of session 9. Session 12 changed the write path. On one machine, 64 clients: 1,037 publishes a second before and 1,886 after, with link reads as fast (6,384 and 6,544).
> With 256 clients and everything mixed, 99 of 100 unpins took under 2.5 s before and under 0.9 s after. All of it is in [performance.md](performance.md#session-12-smaller-and-farther-away).

Measured in session 9 on one machine with 4 cores and 15 GB of memory, which ran the clients too, with
local blocks and `fsync` on (this disk does about 5,400 a second). There was no network between client and server
and no public IPFS. So these numbers are a floor for the server's own work and say nothing about bandwidth, a slow
disk, S3's latency or the DHT. The samples are in [bench/one-server](bench/one-server), the tools in
`scripts/load-server.sh`, `load-index.sh`, `load-kubo.sh` and `git-history.sh`.

## What gives out first

**One database file with one writer.** Everything that changes something commits to SQLite, one after the other,
and each commit waits for the disk. In session 9 that ended at about 780 publishes a second with 2 cores busy; since session 12 publishes that
arrive together share a commit and its flush, and it ends at about 1,900. More clients add waiting and no work. A publish is one small pin. Reading is not held up by it.

Then, in this order:

1. **Kubo's share of a version.** Kubo takes about 300 versions a second and one core. Publishing is
   faster than that, so in a long burst the queue grows, and what waits is not announced on IPFS yet. Nothing is lost,
   and the instance serves it all the same.
2. **The IPNS republish cycle**, on the public network. Offline 100,000 pins take 28 s. On the DHT a put takes seconds, not
   milliseconds: at 30 s and 32 at once, 92,000 pins fill a day, and records die after 48 hours. **This may well be
   the first limit of a real instance**, and nobody has measured it (`scripts/ipns-measure.sh`).
3. **The disk**, with local blocks.
4. **Memory of uploads**, which is bounded by settings: 64 uploads at once took 291 MiB.

## The numbers

Requests a second (and what 95 of 100 waited for at most), before and after this session's changes:

| | 1 client | | 16 clients | | 128 clients | |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| | before | after | before | after | before | after |
| Publish | 165 (8 ms) | 202 (6 ms) | 619 (42 ms) | 786 (30 ms) | 637 (307 ms) | 778 (233 ms) |
| Update | 108 (15 ms) | 166 (7 ms) | 559 (45 ms) | 597 (40 ms) | 595 (349 ms) | 644 (290 ms) |
| Read by link | 620 (2 ms) | 725 (2 ms) | 2,558 (10 ms) | 5,428 (5 ms) | 2,684 (82 ms) | 4,953 (45 ms) |
| Read a block | 2,802 (1 ms) | 4,105 (0 ms) | 13,005 (2 ms) | 18,549 (1 ms) | 12,701 (19 ms) | 19,042 (12 ms) |
| A pin's versions | 5,874 (0 ms) | 7,532 (0 ms) | 5,983 (4 ms) | 13,595 (2 ms) | 5,498 (40 ms) | 12,917 (17 ms) |
| Make a link | 421 (3 ms) | 613 (2 ms) | 892 (37 ms) | 1,240 (29 ms) | 1,346 (176 ms) | 1,632 (134 ms) |
| Unpin | 82 (8 ms) | 84 (8 ms) | 181 (102 ms) | 223 (66 ms) | 198 (792 ms) | 227 (647 ms) |

| Everything mixed | before | after |
| --- | ---: | ---: |
| 1 clients | 464 (6 ms) | 483 (6 ms) |
| of these, unpin | 9 (14 ms) | 10 (14 ms) |
| 16 clients | 1,475 (23 ms) | 2,439 (20 ms) |
| of these, unpin | 31 (29 ms) | 53 (36 ms) |
| 64 clients | 1,423 (77 ms) | 2,370 (55 ms) |
| of these, unpin | 27 (131 ms) | 46 (106 ms) |
| 256 clients | 1,424 (310 ms) | 2,480 (194 ms) |
| of these, unpin | 25 (5,446 ms) | 47 (1,643 ms) |

Before, every request shared one connection to the database, so readers waited for writers; and an unpin
worked through everybody's removals before it answered (D257, D258). Making a link and unpinning write more than once.

**An unpin is the slowest thing a client can ask for**, because it answers only when the blocks have left the store and the
database's log. Up to 64 clients that is a tenth of a second; with 256 at once, when the server is saturated, half of the unpins
take over 0.9 seconds. The server used up to 90 MiB in all these runs and answered every request.

**Uploads** of 1 MB files: 111 a second from one client, 334 from 8, 403 from 64, with 97, 123 and 291 MiB of memory.
Beyond `KUNAI_MAX_STREAMS` clients are told to wait.

**The index by its size**, made synthetically (`kunai-synth`):

| Blocks held | File | Start | Publish, 1 / 32 clients | Link, 1 / 32 | Pin info, 32 | Unpin, 32 | Memory |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 million | 492 MiB | 228 ms | 163 / 663 | 680 / 4,918 | 11,656 | 218 | 36–54 MiB |
| 10 million | 4.8 GiB | 192 ms | 123 / 401 | 731 / 4,957 | 12,703 | 191 | the same |
| 50 million | 24.1 GiB | 81 ms | 139 / 332 | 537 / 5,071 | 15,358 | 168 | the same |

This table was measured with a write-ahead log of up to 16 MiB; with the 4 MiB of D257, writes were up to an eighth slower. It is 6 MiB since D340.
Reads do not feel the size. Writes halve from 1 to 50 million, because the pages they touch are no longer in memory. What does grow with
the size is what reads all of it: `fsck` took 77 s for 1 million blocks (about an hour for 50, if it stays linear), and `backup` copies the file.
The block store did not hold those blocks: 50 million files in one directory were not tried, and an S3 store has no such limit.

**Kubo's queue and the announce set** (offline Kubo):

| | 100,000 versions of 10,000 pins | 1,000,000 versions of 100,000 pins |
| --- | ---: | ---: |
| Queue emptied in | 311 s, 330 versions a second | 3,502 s, 285 a second |
| `/healthz` of the operator meanwhile | 27–116 ms | 3.1 s the first time, then 860 ms falling to 40 |
| Publishing meanwhile, 8 clients | 341–486 a second | 260 a second |
| Server's memory, at most | 106 MiB | 140 MiB |
| Kubo's memory, from 28 MiB to | 347 MiB | 1.7 GiB, 2.4 after a republish |
| Kubo's disk | 490 MiB | 4.6 GiB |
| Block store, index | 914 MiB, 206 MiB | 8.6 GiB, 2.0 GiB |
| Kubo lists what it announces | | 1.1 million records and roots in 21 s |
| One IPNS republish cycle | 12,065 pins in 3.3 s | 101,577 pins in 28 s |

Other work ran on the machine during the larger run; left alone near its end, it did 400 versions a second. What was
measured is that Kubo holds and lists the daily announce set; announcing it to a DHT was not, since there was none.
With a million versions, give Kubo 4 GB.

**Git histories**, one file changed in each commit, no network delay:

| Commits | Push | Clone | Fetch of the second half | Fetch of one |
| ---: | ---: | ---: | ---: | ---: |
| 500 | 2.8 s | 1.3 s | | 0.03 s |
| 1,000 | | 2.4 s | | 0.03 s |
| 2,500 | 6.8 s (1,499) | 5.8 s | | 0.04 s |
| 5,000 | 10.8 s (2,499) | 10.8 s, 75 MiB | 5.7 s | 0.04 s |

All of it is linear, 2.2 ms a commit. With 40 ms to the server, 500 commits took 48 s to clone, two round trips each; they are
now read ahead and take 9.4 s (D259). **A shallow clone is not needed** for histories of this size: at 40 ms, 5,000 commits
take about a minute and a half, once. It would be worth it from some 50,000.

**The app's page.** The 120 MB are Chromium's. An empty page in the same browser takes 90 MB of resident memory, most of it
shared by all pages, and 11 MB of its own. The editor has 34 MB of its own: 13 for the page and its styles, 18 for scripts, 7 for
WebAssembly, less what those share.

| | Resident, before → after | Its own, before → after |
| --- | ---: | ---: |
| `about:blank` | 90 MB | 11 MB |
| The editor, `/` | 140 → 140 MB | 34 → 34 MB |
| `/pins`, signed out | 138 → 131 MB | 33 → 26 MB |
| `/about` | 135 → 130 MB | 31 → 26 MB |

WebAssembly is now loaded when first needed (D260). The editor needs it to seal, so it did not shrink. The rest is the code editor,
which is a feature.

## What was cheap, and is done

Read connections and cached statements (D257); an unpin that waits for itself alone (D258); an index
for it; the republisher and `/healthz` no longer read whole tables into memory; histories are read ahead (D259).

In session 12: publishes and removals that arrive together share a transaction, and all writes share flushes (D319, D320, D328, D329), unpins one emptying of the log (D321, D330), and small blocks one object
of a bucket (D315). What that gave is in [performance.md](performance.md#session-12-smaller-and-farther-away).

## What is not cheap

| Limit | Next | What in today's code would change |
| --- | --- | --- |
| A publish waits for four flushes, one after the other: its files, their folder, the record's folder, the index's log (D329) | A faster disk. Then more servers, each with its own pins | With few clients the wait is the limit, not the processors. Writing index and store at the same time would save flushes, and after a power cut the index could name blocks that are not there. New links and staged uploads still have a transaction each (`db::Db::conn`) |
| One machine holds the index | Postgres. Then several stateless servers | Every SQL statement (SQLite's `ON CONFLICT`, `WITHOUT ROWID`, partial indexes; migrations 6 to 10). What is in memory today and must be shared: rate limits (`limits.rs`), per-pin and per-block locks (`locks.rs`), the lock of `gc.rs`, the counts of streams and connections (`guard.rs`). `serving.lock` keeps two servers apart now, on purpose |
| Local blocks | S3 or R2, which exists today | Nothing, but `fsck --read` and `backup` then pay for every request |
| Blocks pass through the server on the way in | Uploads straight to the store with signed URLs | `repo.rs` counts and hashes blocks as they arrive. The store would have to refuse a block that is not its hash (S3 can check SHA-256), and what a plan allows would be checked when the pin is published |
| Kubo, one version after another | Several operations in one call, or one provider for the whole block address | `kubo_queue.rs` has `PINS = 4` calls at once and waits for each; `pin/add` takes many CIDs. Above a million versions the provider's own memory is the question |
| Republishing on the DHT | Measure first. Then republish only pins that were opened lately, or hand records to a delegated publisher | `state.rs`, `republish_once`: the order is stalest first and takes every live pin |
| Links are counted at each first use a minute | Collect them in memory, write each minute | `grants::find`. Loses at most a minute of "last used" in a crash |

What not to do first: a second server. It buys nothing while both would wait for the same writer, and it breaks the limits
that are in memory. A faster disk comes before it, and S3 for blocks.

## When to move

`kunai_request_seconds` for `/api/v1/publish` over 0.25 s at the 95th of 100, or `kunai_queue_oldest_seconds{queue="kubo"}`
that grows for a day, or an index beyond 25 GB with a backup that no longer ends at night.
