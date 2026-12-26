# Performance

> **The newest numbers are in [Session 12: smaller and farther away](#session-12-smaller-and-farther-away),** the first with a network
> in between. Before that came [A whole repository](#a-whole-repository) (session 10); of the operations before
> that, on another machine, in [One block store](#one-block-store) (session 8). Everything from
> [Times](#times) to [Many pins](#many-pins) is older, and Kubo's second copy of every
> block, which several sections weigh, is gone.
>
> **The tables of sessions 3 and 4 are from before session 6.** The "public" and "private" columns
> of sessions 3 and 4 are kinds of pin that protocol 1 had. Now every pin is encrypted: see [A key per folder](#a-key-per-folder).

How long kunai takes to publish, clone and browse real repositories, beside
git on the same machine, before and after the work of iteration 2,
session 3. Every number comes from `scripts/bench.sh` or a script named
where it is used; the samples are in [docs/bench](bench).

**Read the numbers before session 12 as loopback numbers.** Client, server, Kubo (offline)
and the git server share one 4-CPU cloud machine and its disk, with no
network between them. They show the work each side does, not what a user far
away sees. A real network adds its round trips, and that makes request
counts matter more than here.

**Nothing was switched off.** Signatures, CID checks on every block that
arrives, git ID checks and encryption ran in every kunai number, and the
secret scan in every publish and update of a public pin (private pins are not
scanned). The benchmark passes `--allow-secrets`: the repositories hold test
keys, so the scan runs in full but its findings do not stop the publish. Rate limits and plan limits were raised by configuration, because the
default ones would have been all there was to measure; what they cost is
[measured separately](#what-the-default-limits-cost).

**Sessions.** The tables under Times, Server work and Disk are from session 3.
Session 4 took Kubo off the request path and measured the medium
repository again: [After Kubo left the request path](#after-kubo-left-the-request-path).

## Session 12: smaller and farther away

Every number in this section was measured with a network put in: 0, 20 or 80 ms of round trip between client and server and, where blocks are in MinIO, as much between server and store. A relay holds each byte back by half of that;
it loses nothing and does not limit bandwidth, so a real network of that distance is slower. All of it ran on one machine with 4 cores. The baseline is the code before the session.
**The whole table, every measurement in every profile, is in [REPORT.md](../REPORT.md#every-measurement);** the samples are in [bench/session-12](bench/session-12).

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

Session 10: a pin holds a repository with its branches, tags and all of its history. Client and server on one 4-core cloud machine, loopback, blocks on local disk.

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
session 12 content is compressed before it is encrypted, and it is 6 times: [below](#session-12-smaller-and-farther-away).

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

## One block store

Session 8. Kubo keeps no content any more, blocks are read from the block address, and
files of any size go through in pieces. **This was measured on another machine than the sections
below: a 14-core Mac, other work running on it, client and server on one
computer.** So the code of session 6 was measured again, on this machine, in turns with
the new code. Compare the columns here with each other, not with older tables.

### Small loads: every operation within 10%

The medium repository, medians (fastest–slowest) of 12 to 24 runs a column, in four to eight rounds
that alternated between the old and the new code. Samples: [session 6's
code](bench/before-one-store/medium.json), [new code](bench/one-store/medium.json) and
[new code with its blocks in MinIO](bench/one-store-s3/medium.json) (three runs), read from MinIO's own address.

| Operation | git | Session 6's code | New code | Change | Blocks in MinIO |
| --- | ---: | ---: | ---: | ---: | ---: |
| First publish | 0.80 s (0.73–1.61) | 4.05 s (3.27–5.74) | **3.89 s** (3.25–6.06) | -4% | 11.80 s (9.37–14.13) |
| `kunai update`, 10 files changed |  | 0.58 s (0.52–0.82) | **0.54 s** (0.48–0.56) | -7% | 0.54 s (0.54–0.61) |
| `git push`, 10 files changed | 0.19 s (0.18–0.35) | 0.18 s (0.16–0.21) | **0.18 s** (0.17–0.31) | +2% | 0.25 s (0.24–0.27) |
| `git push`, 10 commits | 0.24 s (0.20–0.45) | 0.23 s (0.17–0.43) | **0.22 s** (0.17–0.33) | -3% | 0.31 s (0.26–0.32) |
| `git clone` | 2.41 s (2.05–4.62) | 3.39 s (2.90–6.22) | **3.31 s** (2.97–6.44) | -2% | 5.58 s (4.68–5.65) |
| `git clone` through a share link |  | 3.45 s (2.84–6.02) | **3.40 s** (2.93–4.70) | -2% | 5.03 s (4.82–5.23) |
| `git fetch`, 10 files changed | 0.17 s (0.15–0.31) | 0.08 s (0.07–0.10) | **0.08 s** (0.07–0.10) | 0% | 0.11 s (0.10–0.12) |
| `git fetch` through a share link |  | 0.09 s (0.07–0.10) | **0.08 s** (0.07–0.10) | -2% | 0.11 s (0.10–0.12) |
| `kunai get` |  | 2.17 s (1.85–3.16) | **2.08 s** (1.84–3.62) | -4% | 2.21 s (1.83–2.53) |
| `kunai get` through a share link |  | 2.10 s (1.89–3.35) | **2.14 s** (1.86–4.27) | +2% | 1.91 s (1.73–2.16) |
| Repository page, 50th | | 0.75 ms | **0.75 ms** | 0% | 1.82 ms |
| Deep directory, 50th | | 2.49 ms | **2.46 ms** | -1% | 7.79 ms |
| Repository page through a link, 50th | | 0.37 ms | **0.37 ms** | -1% | 2.29 ms |
| Deep directory through a link, 50th | | 1.27 ms | **1.24 ms** | -2% | 7.45 ms |

**Target (within 10%, or faster): met for every operation,** with the local store, which is what session 6
had. The spread between runs is wider than most of the changes, so read them as "no
difference seen".

| Disk, medium repository | Session 6's code | New code |
| --- | ---: | ---: |
| After the first publish: block store + index + Kubo | 218 + 44 + 223 = 485 MB | 218 + 44 + 0.2 = **262 MB** |
| After all operations | 444 + 61 + 449 = 954 MB | 444 + 33 + 1.0 = **479 MB** |

With the blocks in MinIO a first publish takes about three times as long: it is 18,700 objects, each its own
request. A clone takes 1.7 times as long. The server is asked for one or two things in a `kunai get` and
spends no measurable CPU on it.

### Big files

`scripts/big-load.sh 5 s3`: one file of 5 GiB of random bytes, blocks in MinIO in Docker,
read from MinIO's own address with no kunai server in the path. The second column has the blocks in the
server's own directory (`scripts/big-load.sh 5 local`), read from the server. One run each; samples in
[docs/bench/big](bench/big).

| | MinIO | Local store |
| --- | ---: | ---: |
| Upload, whole command | 40.7 s, 126 MiB/s | 9.4 s, 542 MiB/s |
| of which the first pass over the file (IDs), before a block is sent | 2.3 s | 2.3 s |
| while blocks are sent | 135 MiB/s | 749 MiB/s |
| `kunai get` | 20.4 s, 251 MiB/s | 15.8 s, 324 MiB/s |
| Server CPU for the upload | 12.1 s | 15.8 s |
| Client CPU: upload, `get` | 33.8 s, 18.9 s | 32.8 s, 19.0 s |
| Client memory at most: upload, `get` | 75, 99 MiB | 70, 123 MiB |
| Unpin, 5,125 blocks: answered after; still served then | 0.50 s; none | 0.83 s; none |

| Target | MinIO | |
| --- | ---: | --- |
| Bytes the server sends for a `kunai get` under 1% of the file | 397 bytes | met |
| Server memory flat and under 512 MB | 202 MiB at most (168 MiB with a file of 0.5 GiB) | met |
| Server disk growth under 1% of the file | 0.23% (the index) | met |
| A resumed upload sends again under 1% of what was stored | 0.04% | met |
| 1 MiB at a random offset in under 1 s | slowest of 30: 0.06 s | met |

- **What limits the MinIO column is MinIO, in Docker on this Mac.** Sixteen writers and readers with no kunai
  between moved 1 MiB objects at 135 MiB/s in and 251 MiB/s out: what kunai reached.
- **What limits a local `get` is one core of the client,** which checks and decrypts: 19.0 s
  of CPU in 15.8 s.
- **What the server can carry:** about 750 MiB/s in, for 15.8 s of CPU per 5 GiB, or roughly 340 MiB per
  CPU second. A 10 Gbit/s link is about 1,190 MiB/s and a 1 Gbit/s link 119 MiB/s. On a server with a
  1 Gbit/s link the link is the limit long before kunai is. On this machine the loopback stands in for the network.
- **Memory** does not follow the size of the file. Uploads share 192 MiB (`KUNAI_UPLOAD_BUFFER_MIB`).
- **20 GiB was not run.** It needs the file, its blocks and the fetched copy, 60 GiB, and 43 GB were free.

## What was measured

| Name | Repository and commit | Files | Size |
| --- | --- | ---: | ---: |
| Small | [pallets/flask](https://github.com/pallets/flask) `49943b5a94413a530761350f04e896f76e8d620e` | 236 | 1.8 MB |
| Medium | [golang/go](https://github.com/golang/go) `215c4c3e561774392ce743a01070ba26e19f3103` | 16,818 | 161.8 MB |
| Large | [rust-lang/rust](https://github.com/rust-lang/rust) `a57d4202f7a8b4200eda0f7ea5c43b8a0a85e943` | 65,577 | 234.9 MB |

Each is one commit's files, without history. Later versions were made by
publishing changes to kunai.

- **Columns.** *Baseline*: the code before any optimization (`cb59b01`), one
  request per block. *After B and C* (`b36c7b6`): one-stream fetch, staging
  from a stream, batch publish. *After D*: the bottleneck fixes. *Stream* and
  *per-block* are the two ways a client can move blocks
  (`KUNAI_TRANSFER`); stream is the default now.
- **git** is `git push`, `git fetch` and `git clone --depth 1` against
  `git http-backend` on loopback. Its time beside `kunai update` is that of
  the same `git push`. Commit time is in neither.
- **Runs.** Five of each operation, three for the large repository; medians,
  with the fastest and slowest in brackets. Page and listing latencies are
  over 200 requests.
- **The machine is not constant.** The baseline and the final runs are hours
  apart, with a reboot between them for the small and medium ones. git itself
  came out 12% to 14% slower in the final small runs and 26% to 42% slower in the final
  medium runs; in the large ones it was within 12%. So the medium improvement is, if
  anything, understated. git's column is from the same run as "after D", which
  is the comparison to trust.

## Times

### Small


**Public pin**, median (fastest–slowest)

| Operation | git | baseline | after B and C, per-block | after B and C, stream | after D, per-block | after D, stream |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| First publish | 0.08 s (0.07–0.13) | 1.05 s (1.00–1.07) | 1.13 s (1.01–1.22) | 1.02 s (0.98–1.06) | 0.22 s (0.19–0.35) | 0.22 s (0.19–0.79) |
| `kunai update`, 10 files changed | 0.06 s (0.05–0.07) | 0.85 s (0.82–0.85) | 0.90 s (0.86–0.92) | 0.92 s (0.85–1.06) | 0.10 s (0.09–0.13) | 0.09 s (0.08–0.10) |
| `git push`, 10 files changed | 0.06 s (0.05–0.07) | 0.11 s (0.10–0.11) | 0.11 s (0.10–0.11) | 0.11 s (0.10–0.11) | 0.11 s (0.08–0.11) | 0.09 s (0.07–0.10) |
| `git push`, 10 commits | 0.07 s (0.07–0.09) | 0.49 s (0.40–0.53) | 0.23 s (0.19–0.23) | 0.22 s (0.21–0.25) | 0.21 s (0.19–0.22) | 0.20 s (0.18–0.25) |
| `git clone` | 0.09 s (0.09–0.10) | 0.14 s (0.13–0.14) | 0.15 s (0.15–0.15) | 0.14 s (0.13–0.17) | 0.14 s (0.13–0.14) | 0.11 s (0.10–0.36) |
| `git fetch`, 10 files changed | 0.05 s (0.05–0.06) | 0.04 s (0.04–0.05) | 0.05 s (0.04–0.05) | 0.09 s (0.08–0.09) | 0.05 s (0.04–0.06) | 0.04 s (0.04–0.04) |
| `kunai get` |  | 0.19 s (0.15–0.23) | 0.20 s (0.19–0.23) | 0.04 s (0.03–0.04) | 0.28 s (0.22–0.31) | 0.04 s (0.04–0.04) |
| Repository page, 50th / 95th |  | 1.2 / 1.6 ms | 1.2 / 1.8 ms | 1.1 / 1.4 ms | 1.4 / 1.8 ms | 1.4 / 2.1 ms |
| Deep directory, 50th / 95th |  | 2.1 / 2.9 ms | 2.2 / 3.6 ms | 2.2 / 3.0 ms | 2.5 / 4.4 ms | 2.5 / 3.6 ms |

**Private pin**, median (fastest–slowest)

| Operation | git | baseline | after B and C, per-block | after B and C, stream | after D, per-block | after D, stream |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| First publish | 0.08 s (0.07–0.13) | 0.21 s (0.20–0.28) | 0.22 s (0.20–0.23) | 0.21 s (0.20–0.24) | 0.20 s (0.19–0.23) | 0.19 s (0.18–0.23) |
| `kunai update`, 10 files changed | 0.06 s (0.05–0.07) | 0.08 s (0.07–0.09) | 0.09 s (0.08–0.10) | 0.08 s (0.08–0.09) | 0.09 s (0.07–0.09) | 0.08 s (0.07–0.08) |
| `git push`, 10 files changed | 0.06 s (0.05–0.07) | 0.11 s (0.10–0.12) | 0.11 s (0.10–0.12) | 0.11 s (0.09–0.12) | 0.09 s (0.08–0.09) | 0.10 s (0.08–0.11) |
| `git push`, 10 commits | 0.07 s (0.07–0.09) | 0.43 s (0.35–0.53) | 0.23 s (0.22–0.25) | 0.19 s (0.19–0.21) | 0.19 s (0.17–0.23) | 0.21 s (0.18–0.24) |
| `git clone` | 0.09 s (0.09–0.10) | 0.14 s (0.14–0.14) | 0.15 s (0.15–0.16) | 0.12 s (0.12–0.13) | 0.14 s (0.13–0.14) | 0.12 s (0.12–0.13) |
| `git fetch`, 10 files changed | 0.05 s (0.05–0.06) | 0.05 s (0.05–0.05) | 0.05 s (0.05–0.05) | 0.05 s (0.04–0.08) | 0.05 s (0.04–0.05) | 0.05 s (0.04–0.05) |
| `kunai get` |  | 0.16 s (0.13–0.18) | 0.20 s (0.15–0.20) | 0.03 s (0.03–0.07) | 0.34 s (0.30–0.44) | 0.04 s (0.03–0.04) |
| Repository page, 50th / 95th |  | 2.6 / 4.3 ms | 3.1 / 4.3 ms | 3.0 / 4.2 ms | 5.2 / 8.1 ms | 4.7 / 6.8 ms |
| Deep directory, 50th / 95th |  | 4.1 / 6.8 ms | 5.2 / 8.8 ms | 5.0 / 8.3 ms | 8.5 / 12.6 ms | 9.9 / 14.1 ms |

### Medium


**Public pin**, median (fastest–slowest)

| Operation | git | baseline | after B and C, per-block | after B and C, stream | after D, per-block | after D, stream |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| First publish | 1.83 s (1.74–2.26) | 87.64 s (84.01–94.87) | 87.62 s (82.66–120) | 87.59 s (82.14–91.91) | 9.09 s (8.55–9.48) | 6.79 s (6.70–7.43) |
| `kunai update`, 10 files changed | 0.11 s (0.09–0.12) | 74.93 s (74.37–75.75) | 75.84 s (74.80–91.03) | 73.54 s (72.97–85.00) | 0.79 s (0.65–0.83) | 0.88 s (0.86–1.02) |
| `git push`, 10 files changed | 0.11 s (0.09–0.12) | 1.13 s (1.09–1.20) | 1.18 s (1.11–1.20) | 1.24 s (1.10–1.34) | 0.37 s (0.35–0.42) | 0.37 s (0.34–0.47) |
| `git push`, 10 commits | 0.12 s (0.11–0.13) | 4.05 s (2.78–5.00) | 1.75 s (1.33–1.86) | 1.60 s (1.43–1.73) | 0.62 s (0.46–0.63) | 0.62 s (0.51–0.67) |
| `git clone` | 3.04 s (2.91–3.23) | 6.47 s (6.31–6.84) | 7.14 s (6.58–7.31) | 5.11 s (4.63–5.36) | 5.12 s (5.01–5.29) | 4.22 s (4.09–4.49) |
| `git fetch`, 10 files changed | 0.10 s (0.09–0.11) | 0.19 s (0.14–0.24) | 0.21 s (0.16–0.29) | 0.21 s (0.17–0.23) | 0.09 s (0.08–0.09) | 0.09 s (0.08–0.10) |
| `kunai get` |  | 13.59 s (11.83–14.09) | 11.81 s (10.33–12.68) | 1.36 s (1.31–1.37) | 15.56 s (14.39–16.37) | 1.85 s (1.76–1.87) |
| Repository page, 50th / 95th |  | 1.4 / 1.6 ms | 1.0 / 1.5 ms | 1.1 / 1.5 ms | 1.3 / 1.9 ms | 1.6 / 2.6 ms |
| Deep directory, 50th / 95th |  | 3.9 / 5.3 ms | 3.8 / 4.9 ms | 3.5 / 4.5 ms | 3.9 / 5.8 ms | 5.0 / 7.3 ms |

**Private pin**, median (fastest–slowest)

| Operation | git | baseline | after B and C, per-block | after B and C, stream | after D, per-block | after D, stream |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| First publish | 1.83 s (1.74–2.26) | 12.69 s (11.95–13.64) | 13.93 s (13.28–14.62) | 11.46 s (11.00–11.64) | 8.46 s (8.32–8.75) | 5.78 s (5.37–6.44) |
| `kunai update`, 10 files changed | 0.11 s (0.09–0.12) | 0.97 s (0.88–1.07) | 1.02 s (0.90–1.09) | 0.98 s (0.95–1.02) | 0.60 s (0.55–0.69) | 0.56 s (0.54–0.68) |
| `git push`, 10 files changed | 0.11 s (0.09–0.12) | 1.14 s (1.12–1.19) | 1.21 s (1.19–1.24) | 1.23 s (1.18–1.24) | 0.38 s (0.35–0.42) | 0.42 s (0.33–1.33) |
| `git push`, 10 commits | 0.12 s (0.11–0.13) | 3.40 s (2.57–3.84) | 1.73 s (1.39–1.80) | 1.61 s (1.40–1.72) | 0.62 s (0.59–7.84) | 0.57 s (0.47–0.59) |
| `git clone` | 3.04 s (2.91–3.23) | 6.89 s (6.70–6.98) | 6.87 s (6.56–7.35) | 5.31 s (4.79–5.52) | 6.24 s (5.73–6.66) | 3.91 s (3.80–3.93) |
| `git fetch`, 10 files changed | 0.10 s (0.09–0.11) | 0.19 s (0.14–0.23) | 0.20 s (0.16–0.23) | 0.20 s (0.15–0.23) | 0.10 s (0.09–0.11) | 0.09 s (0.08–0.11) |
| `kunai get` |  | 13.85 s (12.91–15.84) | 15.49 s (14.33–15.76) | 1.55 s (1.54–1.60) | 20.09 s (19.56–20.36) | 1.69 s (1.54–1.77) |
| Repository page, 50th / 95th |  | 3.9 / 5.1 ms | 4.0 / 4.9 ms | 2.7 / 4.1 ms | 4.5 / 6.0 ms | 4.2 / 6.7 ms |
| Deep directory, 50th / 95th |  | 13.4 / 16.9 ms | 12.3 / 15.4 ms | 9.7 / 14.2 ms | 15.4 / 20.3 ms | 13.2 / 20.1 ms |

### Large


**Public pin**, median (fastest–slowest)

| Operation | git | baseline | after B and C, stream | after D, per-block | after D, stream |
| --- | ---: | ---: | ---: | ---: | ---: |
| First publish | 2.25 s (2.24–2.31) | 213 s (212–216) | 170 s (170–189) | 69.27 s (67.51–72.08) | 26.88 s (26.66–27.42) |
| `kunai update`, 10 files changed | 0.11 s (0.11–0.11) | 126 s (124–128) | 128 s (122–129) | 1.64 s (1.57–1.73) | 1.54 s (1.34–1.78) |
| `git push`, 10 files changed | 0.11 s (0.11–0.11) | 3.11 s (2.97–3.14) | 2.98 s (2.86–3.03) | 0.77 s (0.71–0.80) | 0.73 s (0.68–0.81) |
| `git push`, 10 commits | 0.12 s (0.12–0.13) | 8.77 s (8.27–9.57) | 3.27 s (3.07–3.45) | 0.86 s (0.72–1.01) | 0.92 s (0.87–0.99) |
| `git clone` | 4.89 s (4.79–4.95) | 16.27 s (15.98–16.42) | 8.18 s (8.17–8.61) | 12.04 s (11.20–12.35) | 7.35 s (6.95–8.04) |
| `git fetch`, 10 files changed | 0.12 s (0.11–0.12) | 0.30 s (0.26–0.33) | 0.28 s (0.25–0.31) | 0.13 s (0.13–0.14) | 0.13 s (0.13–0.16) |
| `kunai get` |  | 38.79 s (36.96–40.56) | 4.09 s (4.08–4.11) | 52.74 s (52.72–53.61) | 4.22 s (4.16–4.60) |
| Repository page, 50th / 95th |  | 1.1 / 1.6 ms | 1.3 / 1.7 ms | 1.5 / 2.0 ms | 1.5 / 1.8 ms |
| Deep directory, 50th / 95th |  | 3.1 / 4.7 ms | 3.4 / 4.5 ms | 4.4 / 5.9 ms | 4.2 / 5.3 ms |

**Private pin**, median (fastest–slowest)

| Operation | git | baseline | after B and C, stream | after D, per-block | after D, stream |
| --- | ---: | ---: | ---: | ---: | ---: |
| First publish | 2.25 s (2.24–2.31) | 85.18 s (84.70–85.43) | 39.75 s (39.23–42.74) | 64.06 s (63.26–65.17) | 28.00 s (24.82–28.53) |
| `kunai update`, 10 files changed | 0.11 s (0.11–0.11) | 1.84 s (1.84–1.93) | 1.81 s (1.79–1.91) | 1.20 s (1.15–1.24) | 1.18 s (1.06–1.18) |
| `git push`, 10 files changed | 0.11 s (0.11–0.11) | 3.64 s (3.31–3.97) | 3.35 s (3.18–3.36) | 0.65 s (0.63–0.66) | 0.71 s (0.68–1.19) |
| `git push`, 10 commits | 0.12 s (0.12–0.13) | 9.63 s (8.93–9.66) | 3.77 s (3.57–3.78) | 0.88 s (0.81–0.92) | 0.79 s (0.69–0.80) |
| `git clone` | 4.89 s (4.79–4.95) | 16.39 s (15.96–18.14) | 8.73 s (8.73–8.93) | 13.35 s (12.05–13.57) | 7.98 s (7.59–8.26) |
| `git fetch`, 10 files changed | 0.12 s (0.11–0.12) | 0.29 s (0.28–0.31) | 0.29 s (0.25–0.31) | 0.14 s (0.14–0.15) | 0.14 s (0.13–0.14) |
| `kunai get` |  | 40.55 s (40.00–43.43) | 4.41 s (4.29–4.43) | 51.82 s (51.58–54.57) | 5.13 s (4.54–5.16) |
| Repository page, 50th / 95th |  | 3.0 / 4.9 ms | 3.8 / 6.3 ms | 4.1 / 5.1 ms | 3.8 / 4.9 ms |
| Deep directory, 50th / 95th |  | 9.3 / 14.1 ms | 9.6 / 13.7 ms | 12.1 / 16.6 ms | 10.1 / 12.7 ms |

## After Kubo left the request path

Session 4, medium repository, stream transfers, medians of five
(fastest–slowest); samples in [after-queue](bench/after-queue/medium.json).
**Do not read all of the difference as gain:** git's own push was 16%
faster in this series than in session 3's (1.54 s against 1.83 s), so the machine was too.

| Operation | git | Public: session 3 | session 4 | Private: session 3 | session 4 |
| --- | ---: | ---: | ---: | ---: | ---: |
| First publish | 1.54 s (1.50–1.79) | 6.79 s (6.70–7.43) | 4.66 s (4.55–5.08) | 5.78 s (5.37–6.44) | 4.05 s (3.95–4.34) |
| `kunai update`, 10 files changed | 0.09 s (0.08–0.10) | 0.88 s (0.86–1.02) | 0.64 s (0.61–0.68) | 0.56 s (0.54–0.68) | 0.54 s (0.50–0.58) |
| `git push`, 10 files changed | 0.09 s (0.08–0.10) | 0.37 s (0.34–0.47) | 0.31 s (0.27–0.33) | 0.42 s (0.33–1.33) | 0.33 s (0.24–0.36) |
| `git push`, 10 commits | 0.12 s (0.09–0.13) | 0.62 s (0.51–0.67) | 0.43 s (0.36–0.46) | 0.57 s (0.47–0.59) | 0.42 s (0.35–0.50) |
| `git clone` | 3.06 s (2.85–3.21) | 4.22 s (4.09–4.49) | 3.97 s (3.55–4.20) | 3.91 s (3.80–3.93) | 3.92 s (3.83–4.29) |
| `git fetch`, 10 files changed | 0.09 s (0.08–0.10) | 0.09 s (0.08–0.10) | 0.08 s (0.07–0.10) | 0.09 s (0.08–0.11) | 0.08 s (0.07–0.09) |
| `kunai get` |  | 1.85 s (1.76–1.87) | 1.54 s (1.41–1.71) | 1.69 s (1.54–1.77) | 1.67 s (1.63–1.78) |

- A first publish no longer waits for Kubo. The work is still done: Kubo had
  the medium repository 2.1 to 2.7 s after the answer, and the large one 8.0
  to 8.4 s after it. Until then kunai serves the version and the IPFS node does not.
- The public pushes of this series include the new secret scan.

**The push stalls are gone.** Forty pushes of ten commits in a row, public,
old and new code back to back ([stalls](bench/stalls)):

| Code | Median | Slowest | Over 1 s | Kubo's `block/rm` or `repo/gc` meanwhile |
| --- | ---: | ---: | --- | --- |
| Session 3 | 0.55 s | 38.4 s | 2 (35.5 and 38.4 s) | 34 `block/rm`, 75 s in all |
| Session 4 | 0.49 s | 0.63 s | none | none: the default gap is ten minutes |
| Session 4, gap set to 0 | 0.49 s | 0.70 s | none | 14 collections, median 1.07 s, longest 1.96 s |

Session 3 reported a slowest push of 7.8 s from five runs. Over forty, the
same code did much worse, because the deletions pile up.

**Staging one batch at a time.** Every staging request added up all blocks the
pin had staged. Per request of 60 small blocks, release build
([staging](bench/staging)):

| Blocks staged already | Before | After |
| ---: | ---: | ---: |
| 0 | 5.4 ms | 5.2 ms |
| 10,000 | 15.0 ms | 7.1 ms |
| 20,000 | 30.0 ms | 7.4 ms |
| 40,000 | 59.5 ms | 8.7 ms |
| 80,000 | 121.8 ms | 9.2 ms |

The sum itself went from 116 ms to 0.03 ms at 80,000 blocks. What still grows, a few milliseconds, is
the rest of the request; where was not looked for.

First publish of the large repository, medians of three, old and new code back to back:

| Route | Before | After | Server CPU before | after |
| --- | ---: | ---: | ---: | ---: |
| Per block, public | 67.3 s (65.7–67.7) | 20.5 s (19.6–20.6) | 74.4 s | 34.9 s |
| Per block, private | 70.3 s (68.3–71.5) | 19.3 s (19.2–20.0) | 78.1 s | 33.9 s |
| Stream, public | 30.3 s (30.2–30.9) | 19.9 s (19.2–20.7) | 37.4 s | 36.0 s |

Two changes are in this. The stream route hardly had the staging cost, so its
10 s are what no longer waiting for Kubo saves. The rest of the per-block gain, about 36 s,
is the staging fix. The two routes now take the same time on loopback; over a real
network the 1,096 requests against 29 would still show.

## A key per folder

Session 6, medium repository, medians of five (fastest–slowest). The code from
the [start of the session](bench/before-key-per-folder/medium.json) and the
[new code](bench/key-per-folder/medium.json) ran one after the other on one
machine. Session 4's columns are [its stream series](bench/after-queue/medium.json);
git's own push took 1.54 s in both older series, so they can be compared.

| Operation | git | Session 4, public | Session 4, private | Start of session 6, public | private | A key per folder | through a share link |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| First publish | 1.77 s (1.57–1.88) | 4.66 s | 4.05 s | 4.54 s (4.09–4.86) | 4.19 s (3.82–4.55) | **3.64 s** (3.41–3.77) |  |
| `kunai update`, 10 files changed |  | 0.64 s | 0.54 s | 0.80 s (0.76–0.90) | 0.62 s (0.57–0.64) | **0.73 s** (0.70–0.81) |  |
| `git push`, 10 files changed | 0.09 s (0.09–0.11) | 0.31 s | 0.33 s | 0.37 s (0.31–0.46) | 0.38 s (0.30–0.42) | **0.34 s** (0.31–0.37) |  |
| `git push`, 10 commits | 0.12 s (0.10–0.12) | 0.43 s | 0.42 s | 0.48 s (0.38–0.50) | 0.49 s (0.37–0.50) | **0.47 s** (0.35–0.48) |  |
| `git clone` | 3.04 s (2.87–3.09) | 3.97 s | 3.92 s | 4.14 s (4.13–4.44) | 4.05 s (3.65–4.09) | **3.96 s** (3.90–4.50) | 4.07 s (3.90–4.64) |
| `git fetch`, 10 files changed | 0.10 s (0.09–0.10) | 0.08 s | 0.08 s | 0.10 s (0.09–0.11) | 0.09 s (0.08–0.10) | **0.09 s** (0.08–0.10) | 0.09 s (0.08–0.10) |
| `kunai get` |  | 1.54 s | 1.67 s | 1.69 s (1.67–1.74) | 1.66 s (1.55–1.84) | **1.74 s** (1.60–1.88) | 1.70 s (1.54–1.72) |

| Stored | Session 4, public | Session 4, private | A key per folder | Against private |
| --- | ---: | ---: | ---: | ---: |
| After the first publish | 476.0 MB | 476.1 MB | **484.8 MB** | +1.8% |
| Its blocks | 18,305 | 18,305 | **18,727** | +422 |
| After all operations (two pins of the repository) | 515.7 MB | 946.8 MB | **963.8 MB** | +1.8% |

- **Time: no cost that shows, except in `kunai update`,** about 0.1 s more than a private pin
  took. It takes less than a public one did. Private pins were not scanned for secrets; now every
  pin is, as public ones were. That is the likely cause; the scan was not timed apart.
- **Bytes: 1.8% more.** The same file at two paths used to be one block in a pin. Now
  each path has its own key, so it is two. This repository has 393 such copies among its 16,818
  files; the other 29 blocks were not traced and are probably equal directories.
- **Two pins of the same content share nothing.** That was so for private pins already. For content
  that would have been public it is new: the second pin here costs as much as the first.
- Showing a page to the owner: median 5.5 ms of requests, 4.4 ms before for a private pin; a page by
  share link: 2.9 ms. A directory: 18.0 ms, 15.8 ms before; by link 6.2 ms.

A first run found `git push` asking for the directories it changes twice: 59 requests for ten
files, 37 before. Fixed (D170), it is 35. That run was made on a slower machine and is not kept.

## Server work

Medians. "In Kubo calls" sums calls that ran at the same time, so it can exceed
the wall time. Per-block rows of the fixed code are in the samples.

### Small

| Run | Operation | Client CPU | Server CPU | Kubo CPU | In Kubo calls | Server peak memory | Requests |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| baseline, public | First publish | 0.81 s | 0.16 s | 0.12 s | 0.10 s | 29 MiB | 17 |
| baseline, public | `kunai update`, 10 files changed | 0.78 s | 0.03 s | 0.04 s | 0.03 s | 34 MiB | 26 |
| baseline, public | `git push`, 10 files changed | 0.04 s | 0.03 s | 0.05 s | 0.03 s | 39 MiB | 30 |
| baseline, public | `git push`, 10 commits | 0.09 s | 0.12 s | 0.46 s | 0.31 s | 28 MiB | 67 |
| baseline, public | `git clone` | 0.13 s | 0.05 s | 0.00 s | 0.00 s | 39 MiB | 287 |
| baseline, public | `git fetch`, 10 files changed | 0.04 s | 0.01 s | 0.00 s | 0.00 s | 39 MiB | 28 |
| baseline, public | `kunai get` | 0.07 s | 0.09 s | 0.00 s | 0.00 s | 31 MiB | 292 |
| baseline, private | First publish | 0.03 s | 0.14 s | 0.11 s | 0.08 s | 29 MiB | 17 |
| baseline, private | `kunai update`, 10 files changed | 0.02 s | 0.03 s | 0.03 s | 0.02 s | 29 MiB | 26 |
| baseline, private | `git push`, 10 files changed | 0.04 s | 0.03 s | 0.05 s | 0.03 s | 34 MiB | 30 |
| baseline, private | `git push`, 10 commits | 0.09 s | 0.11 s | 0.36 s | 0.26 s | 27 MiB | 67 |
| baseline, private | `git clone` | 0.13 s | 0.05 s | 0.00 s | 0.00 s | 34 MiB | 287 |
| baseline, private | `git fetch`, 10 files changed | 0.04 s | 0.01 s | 0.00 s | 0.00 s | 34 MiB | 28 |
| baseline, private | `kunai get` | 0.06 s | 0.07 s | 0.00 s | 0.00 s | 26 MiB | 292 |
| after B and C, public/stream | First publish | 0.80 s | 0.14 s | 0.11 s | 0.09 s | 25 MiB | 13 |
| after B and C, public/stream | `kunai update`, 10 files changed | 0.85 s | 0.04 s | 0.04 s | 0.03 s | 40 MiB | 26 |
| after B and C, public/stream | `git push`, 10 files changed | 0.05 s | 0.04 s | 0.05 s | 0.03 s | 53 MiB | 27 |
| after B and C, public/stream | `git push`, 10 commits | 0.07 s | 0.06 s | 0.13 s | 0.10 s | 53 MiB | 28 |
| after B and C, public/stream | `git clone` | 0.13 s | 0.03 s | 0.00 s | 0.00 s | 52 MiB | 6 |
| after B and C, public/stream | `git fetch`, 10 files changed | 0.04 s | 0.01 s | 0.00 s | 0.00 s | 53 MiB | 7 |
| after B and C, public/stream | `kunai get` | 0.03 s | 0.03 s | 0.00 s | 0.00 s | 35 MiB | 6 |
| after B and C, private/stream | First publish | 0.03 s | 0.13 s | 0.10 s | 0.08 s | 25 MiB | 13 |
| after B and C, private/stream | `kunai update`, 10 files changed | 0.03 s | 0.03 s | 0.03 s | 0.02 s | 34 MiB | 26 |
| after B and C, private/stream | `git push`, 10 files changed | 0.04 s | 0.03 s | 0.05 s | 0.03 s | 41 MiB | 27 |
| after B and C, private/stream | `git push`, 10 commits | 0.07 s | 0.06 s | 0.10 s | 0.08 s | 41 MiB | 28 |
| after B and C, private/stream | `git clone` | 0.12 s | 0.03 s | 0.00 s | 0.00 s | 41 MiB | 6 |
| after B and C, private/stream | `git fetch`, 10 files changed | 0.04 s | 0.01 s | 0.00 s | 0.00 s | 41 MiB | 7 |
| after B and C, private/stream | `kunai get` | 0.03 s | 0.03 s | 0.00 s | 0.00 s | 30 MiB | 6 |
| git | First publish | 0.03 s | 0.05 s |  |  |  | 2 |
| git | `git push`, 10 files changed | 0.02 s | 0.03 s |  |  |  | 2 |
| git | `git push`, 10 commits | 0.03 s | 0.03 s |  |  |  | 2 |
| git | `git clone` | 0.07 s | 0.03 s |  |  |  | 3 |
| git | `git fetch`, 10 files changed | 0.03 s | 0.02 s |  |  |  | 3 |
| after D, public/stream | First publish | 0.07 s | 0.14 s | 0.13 s | 0.11 s | 25 MiB | 13 |
| after D, public/stream | `kunai update`, 10 files changed | 0.05 s | 0.03 s | 0.02 s | 0.02 s | 39 MiB | 26 |
| after D, public/stream | `git push`, 10 files changed | 0.04 s | 0.03 s | 0.02 s | 0.02 s | 52 MiB | 27 |
| after D, public/stream | `git push`, 10 commits | 0.07 s | 0.07 s | 0.07 s | 0.09 s | 53 MiB | 28 |
| after D, public/stream | `git clone` | 0.12 s | 0.04 s | 0.00 s | 0.00 s | 52 MiB | 6 |
| after D, public/stream | `git fetch`, 10 files changed | 0.03 s | 0.01 s | 0.00 s | 0.00 s | 53 MiB | 7 |
| after D, public/stream | `kunai get` | 0.03 s | 0.04 s | 0.00 s | 0.00 s | 34 MiB | 6 |
| after D, private/stream | First publish | 0.03 s | 0.13 s | 0.12 s | 0.12 s | 25 MiB | 13 |
| after D, private/stream | `kunai update`, 10 files changed | 0.03 s | 0.04 s | 0.02 s | 0.03 s | 34 MiB | 26 |
| after D, private/stream | `git push`, 10 files changed | 0.04 s | 0.03 s | 0.02 s | 0.02 s | 39 MiB | 27 |
| after D, private/stream | `git push`, 10 commits | 0.07 s | 0.07 s | 0.08 s | 0.09 s | 39 MiB | 28 |
| after D, private/stream | `git clone` | 0.13 s | 0.03 s | 0.00 s | 0.00 s | 39 MiB | 6 |
| after D, private/stream | `git fetch`, 10 files changed | 0.04 s | 0.01 s | 0.00 s | 0.00 s | 39 MiB | 7 |
| after D, private/stream | `kunai get` | 0.03 s | 0.04 s | 0.00 s | 0.00 s | 30 MiB | 6 |

### Medium

| Run | Operation | Client CPU | Server CPU | Kubo CPU | In Kubo calls | Server peak memory | Requests |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| baseline, public | First publish | 75.48 s | 11.50 s | 4.20 s | 3.04 s | 126 MiB | 304 |
| baseline, public | `kunai update`, 10 files changed | 74.39 s | 0.16 s | 0.60 s | 0.24 s | 122 MiB | 39 |
| baseline, public | `git push`, 10 files changed | 0.59 s | 0.13 s | 0.88 s | 0.36 s | 145 MiB | 40 |
| baseline, public | `git push`, 10 commits | 0.89 s | 0.32 s | 6.62 s | 2.78 s | 116 MiB | 77 |
| baseline, public | `git clone` | 6.18 s | 3.24 s | 0.00 s | 0.00 s | 145 MiB | 18307 |
| baseline, public | `git fetch`, 10 files changed | 0.17 s | 0.02 s | 0.00 s | 0.00 s | 145 MiB | 38 |
| baseline, public | `kunai get` | 5.02 s | 6.66 s | 0.00 s | 0.00 s | 119 MiB | 18728 |
| baseline, private | First publish | 1.53 s | 10.84 s | 3.92 s | 2.96 s | 116 MiB | 304 |
| baseline, private | `kunai update`, 10 files changed | 0.56 s | 0.16 s | 0.50 s | 0.22 s | 111 MiB | 39 |
| baseline, private | `git push`, 10 files changed | 0.57 s | 0.13 s | 0.97 s | 0.40 s | 120 MiB | 40 |
| baseline, private | `git push`, 10 commits | 0.80 s | 0.28 s | 4.81 s | 2.19 s | 120 MiB | 77 |
| baseline, private | `git clone` | 6.63 s | 3.37 s | 0.00 s | 0.00 s | 116 MiB | 18307 |
| baseline, private | `git fetch`, 10 files changed | 0.17 s | 0.01 s | 0.00 s | 0.00 s | 120 MiB | 38 |
| baseline, private | `kunai get` | 5.35 s | 6.58 s | 0.00 s | 0.00 s | 108 MiB | 18728 |
| after B and C, public/stream | First publish | 77.68 s | 9.17 s | 4.23 s | 2.90 s | 116 MiB | 21 |
| after B and C, public/stream | `kunai update`, 10 files changed | 73.09 s | 0.16 s | 0.56 s | 0.22 s | 137 MiB | 39 |
| after B and C, public/stream | `git push`, 10 files changed | 0.64 s | 0.15 s | 0.99 s | 0.40 s | 159 MiB | 37 |
| after B and C, public/stream | `git push`, 10 commits | 0.77 s | 0.20 s | 1.27 s | 0.57 s | 159 MiB | 38 |
| after B and C, public/stream | `git clone` | 5.30 s | 1.95 s | 0.00 s | 0.00 s | 159 MiB | 6 |
| after B and C, public/stream | `git fetch`, 10 files changed | 0.19 s | 0.03 s | 0.00 s | 0.00 s | 159 MiB | 7 |
| after B and C, public/stream | `kunai get` | 1.12 s | 1.76 s | 0.00 s | 0.00 s | 133 MiB | 6 |
| after B and C, private/stream | First publish | 1.37 s | 9.13 s | 4.17 s | 3.12 s | 108 MiB | 21 |
| after B and C, private/stream | `kunai update`, 10 files changed | 0.60 s | 0.15 s | 0.47 s | 0.21 s | 138 MiB | 39 |
| after B and C, private/stream | `git push`, 10 files changed | 0.60 s | 0.13 s | 1.06 s | 0.46 s | 180 MiB | 37 |
| after B and C, private/stream | `git push`, 10 commits | 0.77 s | 0.20 s | 1.17 s | 0.57 s | 180 MiB | 38 |
| after B and C, private/stream | `git clone` | 5.39 s | 1.47 s | 0.00 s | 0.00 s | 180 MiB | 6 |
| after B and C, private/stream | `git fetch`, 10 files changed | 0.18 s | 0.01 s | 0.00 s | 0.00 s | 180 MiB | 7 |
| after B and C, private/stream | `kunai get` | 1.32 s | 1.49 s | 0.00 s | 0.00 s | 134 MiB | 6 |
| git | First publish | 0.39 s | 1.74 s |  |  |  | 3 |
| git | `git push`, 10 files changed | 0.04 s | 0.06 s |  |  |  | 2 |
| git | `git push`, 10 commits | 0.05 s | 0.07 s |  |  |  | 2 |
| git | `git clone` | 2.93 s | 0.54 s |  |  |  | 3 |
| git | `git fetch`, 10 files changed | 0.05 s | 0.05 s |  |  |  | 3 |
| after D, public/stream | First publish | 1.99 s | 8.11 s | 4.78 s | 6.92 s | 124 MiB | 21 |
| after D, public/stream | `kunai update`, 10 files changed | 1.16 s | 0.22 s | 0.09 s | 0.07 s | 144 MiB | 39 |
| after D, public/stream | `git push`, 10 files changed | 0.19 s | 0.16 s | 0.07 s | 0.05 s | 165 MiB | 37 |
| after D, public/stream | `git push`, 10 commits | 0.24 s | 0.26 s | 0.14 s | 0.14 s | 165 MiB | 38 |
| after D, public/stream | `git clone` | 5.31 s | 2.05 s | 0.00 s | 0.00 s | 165 MiB | 6 |
| after D, public/stream | `git fetch`, 10 files changed | 0.08 s | 0.03 s | 0.00 s | 0.00 s | 165 MiB | 7 |
| after D, public/stream | `kunai get` | 1.44 s | 2.46 s | 0.00 s | 0.00 s | 140 MiB | 6 |
| after D, private/stream | First publish | 1.34 s | 7.24 s | 3.94 s | 5.91 s | 121 MiB | 21 |
| after D, private/stream | `kunai update`, 10 files changed | 0.48 s | 0.17 s | 0.04 s | 0.04 s | 147 MiB | 39 |
| after D, private/stream | `git push`, 10 files changed | 0.21 s | 0.15 s | 0.05 s | 0.03 s | 182 MiB | 37 |
| after D, private/stream | `git push`, 10 commits | 0.26 s | 0.24 s | 0.10 s | 0.09 s | 182 MiB | 38 |
| after D, private/stream | `git clone` | 4.94 s | 1.57 s | 0.00 s | 0.00 s | 182 MiB | 6 |
| after D, private/stream | `git fetch`, 10 files changed | 0.08 s | 0.01 s | 0.00 s | 0.00 s | 182 MiB | 7 |
| after D, private/stream | `kunai get` | 1.38 s | 1.71 s | 0.00 s | 0.00 s | 143 MiB | 6 |

### Large

| Run | Operation | Client CPU | Server CPU | Kubo CPU | In Kubo calls | Server peak memory | Requests |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| baseline, public | First publish | 131.56 s | 78.22 s | 13.63 s | 9.29 s | 214 MiB | 1096 |
| baseline, public | `kunai update`, 10 files changed | 124.52 s | 0.23 s | 1.73 s | 0.64 s | 169 MiB | 45 |
| baseline, public | `git push`, 10 files changed | 2.02 s | 0.20 s | 1.91 s | 0.73 s | 213 MiB | 43 |
| baseline, public | `git push`, 10 commits | 2.19 s | 0.38 s | 15.63 s | 6.04 s | 226 MiB | 77 |
| baseline, public | `git clone` | 14.95 s | 11.82 s | 0.00 s | 0.00 s | 235 MiB | 68697 |
| baseline, public | `git fetch`, 10 files changed | 0.27 s | 0.02 s | 0.00 s | 0.00 s | 213 MiB | 41 |
| baseline, public | `kunai get` | 14.16 s | 20.23 s | 0.01 s | 0.00 s | 164 MiB | 70549 |
| baseline, private | First publish | 3.32 s | 78.87 s | 14.49 s | 9.92 s | 225 MiB | 1096 |
| baseline, private | `kunai update`, 10 files changed | 1.14 s | 0.18 s | 1.21 s | 0.51 s | 229 MiB | 45 |
| baseline, private | `git push`, 10 files changed | 2.13 s | 0.19 s | 2.58 s | 1.08 s | 260 MiB | 43 |
| baseline, private | `git push`, 10 commits | 2.50 s | 0.41 s | 14.79 s | 6.32 s | 181 MiB | 77 |
| baseline, private | `git clone` | 15.20 s | 11.30 s | 0.01 s | 0.00 s | 260 MiB | 68697 |
| baseline, private | `git fetch`, 10 files changed | 0.26 s | 0.02 s | 0.00 s | 0.00 s | 260 MiB | 41 |
| baseline, private | `kunai get` | 14.96 s | 20.63 s | 0.01 s | 0.00 s | 226 MiB | 70549 |
| after B and C, public/stream | First publish | 130.63 s | 40.26 s | 13.20 s | 9.02 s | 178 MiB | 29 |
| after B and C, public/stream | `kunai update`, 10 files changed | 125.97 s | 0.23 s | 1.73 s | 0.62 s | 219 MiB | 45 |
| after B and C, public/stream | `git push`, 10 files changed | 1.98 s | 0.19 s | 1.68 s | 0.65 s | 266 MiB | 40 |
| after B and C, public/stream | `git push`, 10 commits | 2.13 s | 0.24 s | 1.92 s | 0.77 s | 265 MiB | 38 |
| after B and C, public/stream | `git clone` | 8.68 s | 5.07 s | 0.00 s | 0.00 s | 266 MiB | 6 |
| after B and C, public/stream | `git fetch`, 10 files changed | 0.26 s | 0.03 s | 0.00 s | 0.00 s | 265 MiB | 7 |
| after B and C, public/stream | `kunai get` | 2.62 s | 5.64 s | 0.00 s | 0.00 s | 215 MiB | 6 |
| after B and C, private/stream | First publish | 2.54 s | 35.62 s | 11.91 s | 8.02 s | 170 MiB | 29 |
| after B and C, private/stream | `kunai update`, 10 files changed | 1.15 s | 0.19 s | 1.20 s | 0.51 s | 209 MiB | 45 |
| after B and C, private/stream | `git push`, 10 files changed | 1.98 s | 0.17 s | 2.52 s | 1.03 s | 281 MiB | 40 |
| after B and C, private/stream | `git push`, 10 commits | 2.17 s | 0.22 s | 2.75 s | 1.18 s | 282 MiB | 38 |
| after B and C, private/stream | `git clone` | 9.13 s | 4.74 s | 0.00 s | 0.00 s | 283 MiB | 6 |
| after B and C, private/stream | `git fetch`, 10 files changed | 0.26 s | 0.02 s | 0.00 s | 0.00 s | 281 MiB | 7 |
| after B and C, private/stream | `kunai get` | 3.03 s | 5.00 s | 0.00 s | 0.00 s | 206 MiB | 6 |
| git | First publish | 0.57 s | 2.15 s |  |  |  | 3 |
| git | `git push`, 10 files changed | 0.03 s | 0.07 s |  |  |  | 2 |
| git | `git push`, 10 commits | 0.04 s | 0.08 s |  |  |  | 2 |
| git | `git clone` | 4.58 s | 0.99 s |  |  |  | 3 |
| git | `git fetch`, 10 files changed | 0.08 s | 0.04 s |  |  |  | 3 |
| after D, public/stream | First publish | 4.20 s | 33.08 s | 12.30 s | 18.25 s | 189 MiB | 29 |
| after D, public/stream | `kunai update`, 10 files changed | 2.35 s | 0.26 s | 0.08 s | 0.05 s | 226 MiB | 45 |
| after D, public/stream | `git push`, 10 files changed | 0.52 s | 0.23 s | 0.10 s | 0.06 s | 298 MiB | 40 |
| after D, public/stream | `git push`, 10 commits | 0.59 s | 0.28 s | 0.17 s | 0.15 s | 298 MiB | 38 |
| after D, public/stream | `git clone` | 9.21 s | 5.20 s | 0.00 s | 0.00 s | 298 MiB | 6 |
| after D, public/stream | `git fetch`, 10 files changed | 0.13 s | 0.02 s | 0.00 s | 0.00 s | 298 MiB | 7 |
| after D, public/stream | `kunai get` | 2.68 s | 5.84 s | 0.00 s | 0.00 s | 221 MiB | 6 |
| after D, private/stream | First publish | 2.88 s | 34.56 s | 13.46 s | 19.69 s | 186 MiB | 29 |
| after D, private/stream | `kunai update`, 10 files changed | 1.08 s | 0.21 s | 0.03 s | 0.03 s | 233 MiB | 45 |
| after D, private/stream | `git push`, 10 files changed | 0.52 s | 0.21 s | 0.44 s | 0.03 s | 300 MiB | 40 |
| after D, private/stream | `git push`, 10 commits | 0.50 s | 0.27 s | 0.11 s | 0.09 s | 299 MiB | 38 |
| after D, private/stream | `git clone` | 10.28 s | 5.37 s | 0.00 s | 0.00 s | 300 MiB | 6 |
| after D, private/stream | `git fetch`, 10 files changed | 0.13 s | 0.01 s | 0.00 s | 0.00 s | 299 MiB | 7 |
| after D, private/stream | `kunai get` | 3.43 s | 6.02 s | 0.00 s | 0.00 s | 230 MiB | 6 |

## Disk

"After all operations" includes every version the runs published. Private pins
share no blocks with each other, so the second pin the harness makes for the
git operations is stored in full.

### Small

|  | After first publish | After all operations |
| --- | ---: | ---: |
| working tree | 1.8 MB |  |
| git: `.git` of the author | 0.9 MB |  |
| git: server repository | 0.9 MB | 2.5 MB |
| baseline, private | 7.5 MB (blocks 2.6 MB, index 1.1 MB, Kubo 3.8 MB) | 21.0 MB (blocks 6.8 MB, index 4.9 MB, Kubo 9.2 MB) |
| baseline, public | 7.4 MB (blocks 2.6 MB, index 1.1 MB, Kubo 3.7 MB) | 14.9 MB (blocks 4.1 MB, index 4.9 MB, Kubo 5.9 MB) |
| after D, private/stream | 7.2 MB (blocks 2.6 MB, index 0.8 MB, Kubo 3.8 MB) | 24.7 MB (blocks 8.3 MB, index 5.2 MB, Kubo 11.2 MB) |
| after D, public/stream | 7.2 MB (blocks 2.6 MB, index 0.8 MB, Kubo 3.7 MB) | 18.7 MB (blocks 5.6 MB, index 5.1 MB, Kubo 8.0 MB) |

### Medium

|  | After first publish | After all operations |
| --- | ---: | ---: |
| working tree | 161.8 MB |  |
| git: `.git` of the author | 43.0 MB |  |
| git: server repository | 41.1 MB | 44.7 MB |
| baseline, private | 477.6 MB (blocks 215.1 MB, index 43.1 MB, Kubo 219.4 MB) | 934.1 MB (blocks 436.9 MB, index 56.0 MB, Kubo 441.2 MB) |
| baseline, public | 474.2 MB (blocks 214.9 MB, index 40.1 MB, Kubo 219.2 MB) | 505.8 MB (blocks 221.6 MB, index 58.3 MB, Kubo 225.9 MB) |
| after D, private/stream | 475.3 MB (blocks 215.1 MB, index 40.8 MB, Kubo 219.4 MB) | 946.4 MB (blocks 442.0 MB, index 58.0 MB, Kubo 446.4 MB) |
| after D, public/stream | 475.9 MB (blocks 214.9 MB, index 41.8 MB, Kubo 219.2 MB) | 515.6 MB (blocks 226.7 MB, index 57.8 MB, Kubo 231.1 MB) |

### Large

|  | After first publish | After all operations |
| --- | ---: | ---: |
| working tree | 234.9 MB |  |
| git: `.git` of the author | 63.7 MB |  |
| git: server repository | 55.7 MB | 57.5 MB |
| baseline, private | 1082.4 MB (blocks 461.0 MB, index 149.2 MB, Kubo 472.2 MB) | 2086.4 MB (blocks 927.0 MB, index 213.1 MB, Kubo 946.3 MB) |
| baseline, public | 1080.3 MB (blocks 460.5 MB, index 148.1 MB, Kubo 471.7 MB) | 1148.4 MB (blocks 465.5 MB, index 206.2 MB, Kubo 476.7 MB) |
| after D, private/stream | 1075.9 MB (blocks 461.0 MB, index 142.5 MB, Kubo 472.4 MB) | 2087.6 MB (blocks 930.6 MB, index 207.1 MB, Kubo 949.9 MB) |
| after D, public/stream | 1075.2 MB (blocks 460.5 MB, index 142.9 MB, Kubo 471.7 MB) | 1151.6 MB (blocks 469.0 MB, index 202.2 MB, Kubo 480.3 MB) |

## Where the time went, and what was fixed

The three slowest operations of the medium repository at the baseline were
the first publish, `kunai update` and `kunai get`. Each fix is logged in
[DECISIONS.md](../DECISIONS.md).

| What dominated | Fix | Entry |
| --- | --- | --- |
| The secret scan on the client: 75 of the 87 seconds of a public publish, and nearly all of an update. Eleven patterns were tried on every line | Look for each rule's fixed strings first, run its pattern only on lines that hold one. Same rules, same findings | D117 |
| One request per block: 18,728 of them for one `kunai get` | One-stream fetch, 6 requests | D111 to D114 |
| 304 staging requests per first publish | Staging from a stream, 21 requests | D115 |
| The publish check read blocks one at a time | It reads ahead, in parallel, and still checks in order | D118 |
| Kubo walking all pins to delete the replaced head record, in every publish | Deleted in the background (session 3), then by garbage collection (session 4): see [below](#what-an-unpin-costs) | D119, D124 |
| The git helper asked git one question per file, and compressed on one core | Questions in batches, compression on all cores | D120 |
| 40 ms of delayed acknowledgement on small streams | `TCP_NODELAY` | D121 |
| One publish per commit in a push of several | Batch publish | D116 |

**`kunai update` does not scan only the changed files.** It reads, hashes
and, for a public pin, scans the whole directory every time, because it keeps
no record of what the files were. Only the changed blocks are uploaded, and
the server's work follows the change. For ten changed files that takes
0.88 s for the medium repository's public pin and 0.56 s for a private one (1.54 s and 1.18 s for the large). The difference between public and private is the scan. Skipping
unchanged files needs a local cache of sizes, times and block IDs.
`git push` asks git what changed and reads only that.

**One thing may have got slower.** `kunai get` one block at a time, now only the fallback, may be slower than before. In the tables the large repository went from 38.8 s to 52.7 s. Run back to back, the old code took 43.4 s and the new 48.0 s for a public pin, 46.8 s and 54.0 s for a private one: 11% and 15% slower. That route makes a request per block and varied a lot between runs (a private medium pin took 11.1 s in one series and 20.1 s in the next), so this could be the machine or the code. The cause was not looked for.

## What the default limits cost

The tables above ran with raised limits. This is one first publish of the
medium repository, private, with the default request rates (20 writes at
once, then 12 a minute, per pin). Byte budgets and plan limits were still
raised.

| Code | Result | Requests |
| --- | --- | ---: |
| Before (`cb59b01`) | **Did not finish.** Gave up after 910 s, with 11,646 of 18,302 blocks staged, when one request had waited 15 minutes (`KUNAI_WAIT`). Staged blocks are kept, so a second try resumes | 662 |
| Now | 5.6 s. With raised limits the median was 5.1 s in one series and 5.8 s in another, so the limits cost nothing measurable | 21 |

The old code sends about 280 staging requests, and the limiter paces them. The new
code sends three streams and never meets the limit. The other defaults
still decide what can be published at all:

- The free plan allows 10,000 files and 100 MiB a version, so the medium
  repository does not fit it. The pro plan allows 50,000 files, so the large
  one does not fit that.
- An address may upload a limited number of bytes an hour
  (`KUNAI_RATE_IP_UPLOAD_*`); see [plans.md](plans.md).

## What an unpin costs

### Before: `block/rm`

Kubo's `block/rm` walks every pinned tree to see whether the block is still
in use, and does it once per block, also when one request names many. So the
cost of an unpin is (blocks freed) × (trees pinned on the node).

`block/rm` alone, no kunai involved, on a node holding this many pinned
repositories of 200 files each
([kubo-block-rm.json](bench/unpin/kubo-block-rm.json); one run for 100
blocks, medians of three otherwise):

| Pinned repositories | 1 block | 10 blocks | 100 blocks |
| ---: | ---: | ---: | ---: |
| 20 | 0.04 s | 0.28 s | 2.80 s |
| 50 | 0.08 s | 0.74 s | 7.69 s |
| 100 | 0.15 s | 1.43 s | 14.92 s |
| 200 | 0.29 s | 2.79 s | not run |

Unpinning a whole 200-file repository through kunai (`scripts/bench/unpin_cost.py`,
medians of three):

| Pinned repositories on the node | Before session 3: answer | Session 3: answer | Session 3: Kubo done |
| ---: | ---: | ---: | ---: |
| 20 | 5.9 s | 5.2 s | 7.0 s |
| 100 | 55.0 s | 7.1 s | 32.7 s |

- **Growth was linear in both directions.** By extrapolation (not measured) a
  node with 1,000 such 200-file pins would have needed about seven hours of Kubo time to
  delete the medium repository's 18,302 blocks.
- Session 3 moved most of this out of the request. That hid the cost and did not
  remove it: while Kubo walked, calls that pin waited, and a `git push` with them.

### Now: garbage collection

Since session 4 an unpin only removes pins, and Kubo's `repo/gc` deletes
everything unpinned in one walk. On the same kind of node, one after the
other, no kunai involved ([unpin-queue](bench/unpin-queue); all runs of both series, three each
with 0, 1, 100 and 1,000 blocks of garbage; `block/rm` as above, measured again):

| Pinned repositories | Blocks on the node | `block/rm` of 1 block | 10 blocks | 100 blocks | `repo/gc`, 0 to 1,000 blocks of garbage |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 20 | 4,261 | 0.04 s | 0.34 s | 3.1–3.2 s | 0.05–0.12 s |
| 100 | 21,343 | 0.17 s | 1.5–1.6 s | 16.1 s | 0.20–0.25 s |

A collection costs about as much as deleting one block did, and the amount of
garbage made no visible difference. It does grow with what the node holds: with
the medium repository on the node and pushes going on, it took 1.07 s (median of 14; longest 1.96 s).

What other Kubo calls wait when they start 0.02 s after a collection:

| Call | Idle | During, 20 repositories | During, 100 repositories |
| --- | ---: | ---: | ---: |
| `pin/add`, `pin/rm` | 0.01–0.02 s | 0.02–0.08 s | 0.16–0.24 s |
| `block/put`, `block/get`, `pin/ls` | 0.01–0.02 s | 0.01–0.12 s | 0.01–0.08 s |

- **Pin calls wait for the whole collection**, the others do not. No kunai
  request waits, since none calls Kubo; imports in the queue do.
- Because `block/put` goes on during a collection, a block that is put but not
  yet pinned can be deleted. In these runs several `pin/add` calls failed for
  that reason. kunai never runs the two together (DECISIONS D124).

Unpinning a whole 200-file repository through kunai, the same day, old code and new
(medians of three; new with the minimum gap set to 0, so that each unpin is
followed by its collection):

| Pinned repositories on the node | Session 3: answer | Kubo done | Now: answer | Now: gone from Kubo |
| ---: | ---: | ---: | ---: | ---: |
| 20 | 5.38 s | 7.50 s | 0.11 s | 0.12 s |
| 100 | 5.23 s | 37.5 s | 0.13 s | 0.27 s |

With the default settings the collection comes up to ten minutes after the
one before, and an hour after the removal at the latest. kunai stops serving an
unpinned version at once in every case.

## Where kunai is slower than git, and why

- **No delta compression.** git sends a compressed pack: 43 MB for the medium
  repository's 162 MB. kunai sends and stores whole files. On loopback that costs
  CPU; on a real link it costs transfer time. (Since session 12 each file is compressed
  before it is sealed, so it is the compressed size. There are still no differences.)
- **Whole-file storage, twice** (once, since session 8). The instance kept its own copy of every
  block and Kubo another, plus an index. That was about 3 times the
  working tree, and 11 times git's repository, on the medium one. Small files
  cost more: the large repository takes 4.6 times its working tree. A private
  pin does not share blocks with other pins.
- **Verification.** Every block is hashed on arrival, and every git object ID
  is computed again. `git clone` through kunai then writes a pack that
  `git index-pack` hashes once more: when profiled, about half of a medium
  clone was git's own indexing and checkout.
- **Kubo** (gone in session 8). Every new block was written to Kubo a second time. The publish no longer waits for it, but the work is done on the same box: in a first publish of the medium repository about 4 to 5 s of Kubo's CPU beside the server's 8.
- **Encryption** is a small cost. On the medium repository private pins are as
  fast as public ones, because they are not scanned for secrets and their
  streams are not compressed. On the large one, clone and `kunai get` of a
  private pin take 9% and 22% longer.
- **Many small objects.** Every file is one block, one database row, one
  stored file and one Kubo block. The large repository shows it: four times the
  files of the medium one, 1.5 times the bytes, about 4 times the time to
  publish.

## What would close each gap

None of what is left here was built. Sizes are rough: S is days, M is one to two weeks,
L is more.

| Gap | What it needs | Size | Format change |
| --- | --- | --- | --- |
| ~~A collection walks everything the node pins~~ (session 8: there are no collections) | Kubo reading the instance's store (next row), or a node that keeps reference counts as kunai does | L | No |
| ~~Disk: a second copy of every block in Kubo~~ (session 8: gone) | Kubo reading the instance's store through a datastore plugin or a small Bitswap server | L | No |
| First publish: a file and a request into Kubo per block | Import whole streams (`dag/import`); store small blocks in packs on the instance | M | No |
| `kunai update` reads everything | A local cache of size, time and block ID per file | S | No |
| `kunai get` and clone of private pins send full size | Compress before sealing | M | Yes |
| Transfer and storage of changed files | Content-defined chunking, or deltas between versions | L | Yes |
| Clone: objects hashed twice | Write the pack index in the helper instead of running `git index-pack` | M | No |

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

## Many pins

Session 7: one seed with 10,000 real pins, `scripts/many-pins.sh`, samples in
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

