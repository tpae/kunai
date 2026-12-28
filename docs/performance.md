# Performance

How long kunai takes, what it stores, and what one server carries.

| | |
| --- | --- |
| [Smaller and farther away](#smaller-and-farther-away) | The newest: real repositories, with 0, 20 and 80 ms to the server and the store |
| [A whole repository](#a-whole-repository) | Histories of thousands of commits |
| [What one server carries](#what-one-server-carries) | What gives out first, and when to move |
| [Many pins](#many-pins) | 10,000 pins of one seed |
| [Repeating this](#repeating-this) | The commands |

The samples are in [docs/bench](bench). Everything but the first part was measured **over loopback**: client, server, Kubo
(offline) and git share one machine and its disk. That shows the work each side does, not what a user far away sees. **Nothing was
switched off:** signatures, the CID of every block that arrives, git's IDs and encryption ran in every number, and the secret
scan in every publish; only rate and plan limits were raised. What was measured before that is in
[history](history/performance-sessions-3-to-8.md).

## Smaller and farther away

Every number in this section was measured with a network put in: 0, 20 or 80 ms of round trip between client and server and, where blocks are in MinIO, as much between server and store. A relay holds each byte back by half of that;
it loses nothing and does not limit bandwidth, so a real network of that distance is slower. All of it ran on one machine with 4 cores. The baseline is the code before the session.
**The whole table, every measurement in every profile, is in [the report of that session](history/reports/session-12.md#every-measurement);** the samples are in [bench/session-12](bench/session-12).

| Target | Baseline | Now | |
| --- | ---: | ---: | --- |
| flask's history at no more than 6 times git's size | 16.43 | **5.98** | met, by 0.3% |
| Publish and clone no slower in any profile: small pins, Go, flask | | up to 97% faster, none slower | met |
| ...and a 1 GiB file of random bytes | 4.86 s, 5.94 s, 8.12 s at 0, 20, 80 ms | 5.70 s, 6.44 s, 8.99 s | **missed: 8 to 17% slower** (MinIO: 7 to 12%) |
| 1 KiB inserted near the start of 1 GiB uploads under 2% | 100% | 0.09% (1.0 MB) | met |
| First publish of Go into MinIO within 2 times the local store, loopback | 1.62 times | 3.78 s against 4.28 s: 0.88 times | met |
| ...and within 3 times at 20 ms | 2.7 times | 5.63 s against 4.68 s: 1.2 times | met |
| 64 clients: 3 times the publishes a second | 1,037 | 1,886: 1.8 times (2.2 at 20 ms) | **missed: 60% of the target** |
| ...with link reads no slower | 6,384 | 6,544 | met |
| The panel usable in under 1 s at 20 ms with 10,000 pins | 455 ms | 440 ms | met, and was before |
| A clone of flask at 20 ms within 5 times git's from a local bare repository | 7.79 s: 13.8 times | 3.55 s against 0.62 s: 5.7 times | **missed by 14%** |
| `kunai get` of Go at 20 ms within 1.5 times its loopback time | 1.32 times | 1.28 s against 1.17 s: 1.09 times | met |

| At 80 ms, blocks in MinIO | Before | After |
| --- | ---: | ---: |
| First publish of the Go repository | 63.0 s | 10.7 s |
| `kunai get` of it | 99.0 s | 4.1 s |
| Import of flask's history | 1,005 s | 31.8 s |
| Clone of it | 438 s | 21.1 s |

**The app, first load.** Before a shared link's content shows: 9 requests and 120 kB before, 14 and about 120 kB after, in the same time (142 ms at 20 ms), since the additional ones run side by side. The whole page: 2.12 MB before, 0.84 MB after, in 20 requests. The start page is ready after 401 ms before and 209 after, at 20 ms;
1,368 and 584 at 80 ms. The WebAssembly and the editor are loaded when they are needed, as before.

**Where the time goes now.** A clone of flask spends it on the processor: opening and unpacking blocks, compressing them again for git, and git's own index. Distance adds 0.4 s at 20 ms. A publish of small pins waits for the disk: its files, their folder, the record's folder, the index's log. A large file costs
1.25 s of processor time a GiB more than before, to find where to cut; that shows on the loopback device and less behind a real link. Two things are slower and small: a range of 1 MiB at loopback (25 ms, was 20), because pieces are smaller and compression is tried before the plain label, and
the slowest 1% of requests in a saturated mix with the blocks in MinIO, which vary from run to run by more than the two builds differ.

**Stored.** The Go repository, 16,818 files, takes 40.9 MB where it took 165. flask: 75.5 MB where it took 207.7; 48.0 of them are files, the rest folders and version records, which are mostly hashes and do not get much smaller.

**Memory.** The CLI takes under 90 MiB for a file of 1 GiB, as before. The server takes 100 MiB while 1 GiB arrives and 110 for 3 GiB. A clone of flask takes it to 212 MiB, and to 259 with the blocks in MinIO, where it was 142 and 89:
up to 32 MiB of packs are kept to be read from, and a stream reads 32 versions ahead.

To repeat it (about 40 minutes for one build; `--bin` takes programs that are built already):

```bash
scripts/net-bench.sh my-run
```

```bash
python3 scripts/bench/net-table.py base my-run --wide
```

## A whole repository

A pin holds a repository with its branches, tags and all of its history. Client and server on one 4-core cloud machine, loopback, blocks on local disk.

### An existing repository, imported

flask with all of its history: 5,607 commits, 1,738 of them merges, 69 tags, 4 branches. `scripts/import-test.sh https://github.com/pallets/flask`:

| | kunai | git, from a local bare repository | Target | |
| --- | ---: | ---: | ---: | --- |
| `git push` of everything to a new pin | 20.3 s, 138 MiB of memory | | 10 min | met |
| `git clone` | 4.85 s (4.54–4.95), 96 MiB | 0.70 s (0.67–0.74), 18 MiB | 5 times | **missed: 6.9 times** |
| `git push` of one new commit | 0.10 s | | 2 s | met |
| `git clone --depth 1` | 0.10 s | | | |
| Stored | 198.0 MiB in 26,617 blocks | 12.1 MiB | none | 16.4 times |

The time grows with the commits: pushed in four steps of 1,397, 1,470, 1,308 and 1,391 commits it took 4.2, 5.3, 5.0 and 5.9 seconds, that is 3.0, 3.6, 3.8 and 4.2 ms
a commit. It is not quite level because flask's later commits change larger files: 24, 26, 31 and 38 KiB of new content a commit. Every ref and object was the same on both
sides, and `git fsck` says the same of both.

The clone took 9.5 s at first. What was changed, and what was tried and given up, is in [D284](../DECISIONS.md). Other runs of the last version gave 4.2 to 4.6 s. What is left is time for each block (hash,
open, look up), compressing for git what kunai stores uncompressed, and git's own check of the pack (1.4 s).

Why 16 times git's size: git stores the difference between two versions of a file, compressed. kunai stores each version of a file whole, and encrypted, so it did not compress. Since
then content is compressed before it is encrypted, and it is 6 times: [below](#smaller-and-farther-away).

### A large file with a history

A file of 1 GiB changed a little in three commits on two branches (`KUNAI_TEST_BIG_MIB=1024 cargo test --release -p kunai-cli --test big a_large_file_with_a_history -- --nocapture`):

| | Time | Memory of the client | Blocks |
| --- | ---: | ---: | ---: |
| `git push` of all three | 17.4 s | 45 MiB | 1,030 MiB stored for 3 GiB of versions |
| `git clone --depth 1` | 40.0 s | 121 MiB | 1,032 read |
| Full `git clone` | 98.6 s | 120 MiB | 3,083 read |

**What a full clone costs:** git has no way to share pieces between versions of a file when it receives them, so every version is fetched and written whole: three
times the network and time of a shallow one, and 4.2 GiB on disk for a file of 1 GiB (three versions in git's pack and one in the working tree). With `--depth 1` it is one version.
Memory does not follow the size: with a file of 192 MiB the same steps took 49, 117 and 116 MiB.

### What it cost everything else

The operations of the earlier sections, measured again in turns: the code before this session, then this one. Target: within 10%. Samples:
[docs/bench/whole-repository](bench/whole-repository/turns.json); medians of 9 to 30 runs, 3 for the last two rows.

| Operation, by the owner | Small pin before | after | | Go repository before | after | |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| First publish | 0.167 s | 0.192 s | **+15%** | 7.47 s | 6.38 s | -15% |
| `kunai update`, 10 files changed | 0.098 s | 0.100 s | +2% | 0.529 s | 0.547 s | +4% |
| `git push`, 10 files changed | 0.097 s | 0.097 s | +1% | 0.329 s | 0.344 s | +5% |
| `git push`, 10 commits | 0.127 s | 0.135 s | +6% | 0.390 s | 0.420 s | +8% |
| `git clone` | 0.085 s | 0.087 s | +3% | 3.28 s | 3.23 s | -1% |
| `git fetch`, 10 files changed | 0.036 s | 0.035 s | -2% | 0.070 s | 0.072 s | +3% |
| `kunai get` | 0.031 s | 0.029 s | -7% | 1.41 s | 1.37 s | -3% |
| Repository page | 3.3 ms | 3.0 ms | -8% | 2.9 ms | 3.3 ms | **+12%** |
| Deep directory | 6.0 ms | 5.5 ms | -8% | 9.5 ms | 9.8 ms | +3% |

Through a share link every operation was within 10%.

**Two of eighteen are over.** The first publish of the small pin is 25 ms slower at the median. All but the upload of the blocks takes 2 to 3 ms longer
(84 to 89 ms against 82 to 87), for reading back the pin's names. The rest is the upload, whose code on the server did not change and which took 76 to 142 ms
from round to round with the old code alone. The same goes for the Go repository, where a first publish takes 8.7 s on a fresh server and 6.2 s after that, before and after, and the medians say little.
The Go repository's page is 0.4 ms slower on three samples a side.

A push was 14% slower at first, as it started six `git` programs in place of two. It starts one now (`git`: `an_everyday_push_starts_few_programs`).

## What one server carries

> The tables below are from before publishes that wait together shared a commit. With that, on one machine, 64 clients: 1,037 publishes a second before and 1,886 after, with link reads as fast (6,384 and 6,544).
> With 256 clients and everything mixed, 99 of 100 unpins took under 2.5 s before and under 0.9 s after. All of it is in [performance.md](#smaller-and-farther-away).

Measured on one machine with 4 cores and 15 GB of memory, which ran the clients too, with
local blocks and `fsync` on (this disk does about 5,400 a second). There was no network between client and server
and no public IPFS. So these numbers are a floor for the server's own work and say nothing about bandwidth, a slow
disk, S3's latency or the DHT. The samples are in [bench/one-server](bench/one-server), the tools in
`scripts/load-server.sh`, `load-index.sh`, `load-kubo.sh` and `git-history.sh`.

### What gives out first

**One database file with one writer.** Everything that changes something commits to SQLite, one after the other,
and each commit waits for the disk. That used to end at about 780 publishes a second with 2 cores busy; now publishes that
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

### The numbers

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

### What was cheap, and is done

Read connections and cached statements (D257); an unpin that waits for itself alone (D258); an index
for it; the republisher and `/healthz` no longer read whole tables into memory; histories are read ahead (D259).

Later: publishes and removals that arrive together share a transaction, and all writes share flushes (D319, D320, D328, D329), unpins one emptying of the log (D321, D330), and small blocks one object
of a bucket (D315). What that gave is in [performance.md](#smaller-and-farther-away).

### What is not cheap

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

### When to move

`kunai_request_seconds` for `/api/v1/publish` over 0.25 s at the 95th of 100, or `kunai_queue_oldest_seconds{queue="kubo"}`
that grows for a day, or an index beyond 25 GB with a backup that no longer ends at night.

## Many pins

One seed with 10,000 real pins, `scripts/many-pins.sh`, samples in
[docs/bench/many-pins.jsonl](bench/many-pins.jsonl). Release builds, headless
Chromium, client and server on one 4-CPU machine, no network between them.
Medians of five where a range is given. The write limits were raised so that
the pins could be made; they do not touch what is measured.

"In order" is right after the pins were made. "Spread" is after 200 pins from
all over the list changed, so that the newest rows are in most of the 157 files.

| | In order | Spread | Target | |
| --- | ---: | ---: | ---: | --- |
| Browser: sign-in to a usable panel, **with** fetching the account pin | 284 ms (258–356) | 536 ms (456–594) | 1,000 ms after fetching | met |
| Browser: uploaded when one pin is added, the pin included | 28.5 kB | 27.8 kB | 100 kB | met |
| CLI: the same, HTTP headers included | 30.7 kB | 31.4 kB | 100 kB | met |
| Browser: downloaded to open the panel | 60 kB, 35 requests | 205 kB, 70 requests | | |
| Browser: opening `/pins` again | 105 ms (83–125) | 218 ms (199–251) | | |
| Browser: reading the rest of the list, once, when search is opened | 477 ms, 1.26 MB | 371 ms, 1.11 MB | | |
| Browser: one search, drawn | 3.2 ms, slowest 8.3 | 3.8 ms, slowest 10.3 | | |
| Browser: memory of the page's process, first rows | 150 MB | 152 MB | | |
| Browser: the same, all pins read and searched | 167 MB | 166 MB | | |
| CLI: `kunai pins`, all | 178 ms, 1.30 MB | 175 ms, 1.30 MB | | |
| CLI: `kunai pins --search` | 81 ms | 74 ms | | |

- The same page without a key or pins takes 121 MB, so 10,000 pins cost about 45 MB.
- Every `kunai pins` fetches the whole list: the CLI keeps no blocks between runs.
- Finding all pins from the seed (`kunai pins --rebuild`) took 9.3 s, 35.7 MB down
  and 5.9 MB up. Making the 10,000 pins took 12.6 s.
- 35 to 70 small requests are nothing on loopback. Over a real network the browser
  runs them a few at a time, so the first panel will take several round trips more; that
  was not measured.

## Repeating this

```bash
eval "$(scripts/setup.sh --env)"
```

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
