# Kunai iteration 2, session 12: smaller on disk, faster over a network

Content is compressed before it is sealed, large files are cut where their content says, small blocks share an object in an object store, writes that
arrive together share a transaction, and many blocks come in one request. Branch `claude/ecstatic-cori-4ahgda`, from the default branch, which holds session 11.
Choices are D309 to D340 in [DECISIONS.md](../../../DECISIONS.md); the designs are in SPEC.md under [Compression](../../../SPEC.md#compression), [Cutting](../../../SPEC.md#cutting) and [Packs](../../../SPEC.md#packs).
**Nothing that existed is sealed, signed or derived differently.** What is stored today stays as it is and readable.

flask's whole history now takes 5.98 times git's size, where it was 16.4. Into and out of an object store 80 ms away, a repository goes up to 30 times faster. **Three targets are missed:**

- **64 clients publish 1.8 times as fast as before, not 3 times.** A publish waits for four flushes of the disk, one after the other, and no order that keeps every promise needs fewer (D329).
- **A clone of flask at 20 ms takes 5.7 times git's time, not 5.** It was 13.8. What is left is processor time on the four cores that client, server and git share.
- **Publishing 1 GiB of random bytes is 8 to 17% slower than before.** That is the price of finding out where to cut, about 1.25 seconds of processor time for each GiB, on data that gains nothing from compression.

## How to check it

```bash
scripts/setup.sh           # new: a C compiler for zstd; clang 18 to rebuild the browser's module
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all      # or s12, this session's gate alone
scripts/net-bench.sh mine  # the measurements below, about 40 minutes
```

**Result:** `scripts/verify.sh all` passed as one run on Linux, at commit `bbc223fb`: exit 0, all 28 gates, 121 minutes, 18 GB of disk at the most. 449 tests ran in debug and 440 in release, where 14 are ignored by name: 9 need kill points, which a release build has not, 2 are tools, and 3 belong to the scale scripts, which `verify.sh` does not run.
After it only documents changed, and one test of those scripts.

**The scale scripts** ran on their own afterwards. `scripts/git-scale-test.sh` passes (10,000 files: clone 4.7 s, push of one commit 0.20 s). `scripts/scale-test.sh` failed at first, and does so on the default branch too: `free_plan_refuses_the_scale_repository` uploaded the small files alone, which fit the free plan, since large ones are made as they are sent. It now uploads both, and the script passes.

It was not the first try. What stopped the earlier ones:

- `big.localhost` did not resolve on this machine. The gate stopped and named the line for `/etc/hosts` that helps.
- Two new tests of packs need kill points and were not ignored in release builds.
- A new test of the git helper started two servers at once, which wait for each other when Kubo is there. It hung for half an hour.
- `big-load.sh` found the server's disk growing too much: a real fault (D340, below).
- `m6-e2e.sh` stumbled over a link ID with a "-" in front.
- `a_pack_that_was_never_finished_goes` looked for a row an instant before it was deleted. It now waits for both; 18 runs on a busy machine passed after that.

**CI does not run.** GitHub starts no job, as since session 9 (billing). Everything here was checked by `scripts/verify.sh` on Linux and by nothing else.

## What you have to do

1. **Before an upgrade, read [docs/self-hosting.md](../../../docs/self-hosting.md#the-cdn-rule).** Beside a CDN that reads the bucket itself, small blocks need rule 5, and packs stay off there until you turn them on (`KUNAI_PACKS=on`). With a bucket behind the server they turn on by themselves.
2. **There is no way back for what is written from now on.** An older `kunai` cannot read a pin with compressed blocks ("decryption failed: tree block"), and an older server cannot read packs. Upgrade clients first, back up, then the server.
3. **Send the review brief out with its two new sections,** [8](../../../docs/crypto-review-brief.md#8-compression-inside-the-seal) and [9](../../../docs/crypto-review-brief.md#9-where-a-large-file-is-cut).
4. Decide about compression by default. It leaks through size where somebody else's text lies beside a secret in one file; [the threat model](../../../docs/threat-model.md#compression) says what an attacker needs. `kunai compression <pin> off` turns it off.

## The targets

Medians, blocks on the local disk unless it says MinIO. 0, 20 and 80 ms are round trips.

| Target | Baseline | Now | |
| --- | ---: | ---: | --- |
| flask's history at no more than 6 times git's size | 16.43 | **5.98** | met, by 0.3% |
| Publish and clone no slower in any profile: small pins, Go, flask | | up to 97% faster; the largest loss is 4% (0.02 s) in an update of ten files, within noise | met |
| ...and a 1 GiB file of random bytes | 4.86 s, 5.94 s, 8.12 s at 0, 20, 80 ms | 5.70 s, 6.44 s, 8.99 s | **missed: 8 to 17% slower** (MinIO: 7 to 12%) |
| 1 KiB inserted near the start of 1 GiB uploads under 2% | 100% | 0.09% (1.0 MB) | met |
| First publish of Go into MinIO within 2 times the local store, loopback | 1.62 times | 3.78 s against 4.28 s: 0.88 times | met |
| ...and within 3 times at 20 ms | 2.7 times | 5.63 s against 4.68 s: 1.2 times | met |
| 64 clients: 3 times the publishes a second | 1,037 | 1,886: 1.8 times (2.2 at 20 ms) | **missed: 60% of the target** |
| ...with link reads no slower | 6,384 | 6,544 | met |
| The panel usable in under 1 s at 20 ms with 10,000 pins | 455 ms | 440 ms | met, and was before |
| A clone of flask at 20 ms within 5 times git's from a local bare repository | 7.79 s: 13.8 times | 3.55 s against 0.62 s: 5.7 times | **missed by 14%** |
| `kunai get` of Go at 20 ms within 1.5 times its loopback time | 1.32 times | 1.28 s against 1.17 s: 1.09 times | met |

## Every measurement

Baseline is the default branch at `89a00a19`, "after" is `db1ef0b3`. The round trip lies between client and server, and in MinIO's case also between server and store. Medians: two rounds in which the two builds took turns, one to three runs in each, but for the baseline in MinIO,
which was measured in one round (its cell at 80 ms alone takes 50 minutes). Client, server and store shared 4 cores. Differences under about 10% are within what the same build does from one run to the next. Every sample is in [docs/bench/session-12](../../../docs/bench/session-12).

Two changes came after the table. The index's log starts over earlier and whoever writes (D340): the load test, two runs of each build in turns, differs by less than 8% in every number, up and down. And the server gives freed memory back (D339). Measured at 0 ms, in turns with the build of the table, it was between 7% faster and 9% slower in the times of Go, flask and the large file, about as far apart as two runs of `git clone`, which it does not touch (`with-d339`, `without-d339`). With it the server takes
95 MiB at most while 1 GiB is published to the local disk, where the table's build took 327 and the baseline 103.

`x64` and `x256` are clients at once; "p99" is the time that 99 of 100 stay under. "Sent and received" is what passed between client and server. No request failed.

**What got worse beside the targets:** with everything at once into MinIO (`x256 mixed`), the slowest 1% of publishes take 45% longer at 20 ms and 114% longer at 80 ms (660 ms, now 1,412), and at 0 ms the slowest links 30% longer. The number of requests a second did not fall in these. The cause was not looked for.

### Blocks on the local disk

| | 0 ms: before | after |  | 20 ms: before | after |  | 80 ms: before | after |  |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| pins: get | 0.013 s | 0.011 s | -15% | 0.179 s | 0.177 s | -1% | 0.661 s | 0.660 s | -0% |
| pins: publish | 0.043 s | 0.040 s | -8% | 0.489 s | 0.478 s | -2% | 1.76 s | 1.74 s | -1% |
| go: clone | 3.85 s | 2.21 s | -43% | 4.17 s | 2.26 s | -46% | 6.05 s | 2.80 s | -54% |
| go: clone, sent and received | 165.7 MB | 41.56 MB | -75% | 165.7 MB | 41.56 MB | -75% | 165.7 MB | 41.56 MB | -75% |
| go: get | 1.30 s | 1.17 s | -10% | 1.72 s | 1.28 s | -26% | 4.34 s | 1.97 s | -55% |
| go: publish | 5.97 s | 4.28 s | -28% | 7.01 s | 4.68 s | -33% | 7.90 s | 6.49 s | -18% |
| go: stored | 165.0 MB | 40.85 MB | -75% | 165.0 MB | 40.84 MB | -75% | 165.0 MB | 40.85 MB | -75% |
| go: objects | 18,736 | 18,740 | +0% | 18,736 | 18,740 | +0% | 18,736 | 18,742 | +0% |
| go: update10 | 0.523 s | 0.544 s | +4% | 1.78 s | 1.81 s | +2% | 5.53 s | 5.46 s | -1% |
| go: update10, sent and received | 1.66 MB | 1.20 MB | -28% | 1.66 MB | 1.20 MB | -28% | 1.66 MB | 1.20 MB | -28% |
| flask: clone | 4.72 s | 3.13 s | -34% | 7.79 s | 3.55 s | -54% | 16.70 s | 5.66 s | -66% |
| flask: clone, sent and received | 232.9 MB | 108.2 MB | -54% | 232.9 MB | 108.2 MB | -54% | 232.9 MB | 108.2 MB | -54% |
| flask: git clone | 0.603 s | 0.623 s | +3% | 0.566 s | 0.621 s | +10% | 0.594 s | 0.573 s | -4% |
| flask: import | 18.81 s | 15.25 s | -19% | 22.37 s | 15.41 s | -31% | 23.99 s | 17.63 s | -27% |
| flask: import, sent and received | 210.4 MB | 78.26 MB | -63% | 210.4 MB | 78.26 MB | -63% | 210.4 MB | 78.26 MB | -63% |
| flask: shallow | 0.093 s | 0.083 s | -11% | 0.304 s | 0.294 s | -3% | 0.905 s | 0.891 s | -2% |
| flask: stored | 207.7 MB | 75.52 MB | -64% | 207.7 MB | 75.52 MB | -64% | 207.7 MB | 75.52 MB | -64% |
| flask: objects | 26,633 | 26,633 | +0% | 26,633 | 26,633 | +0% | 26,633 | 26,633 | +0% |
| flask: stored / git | 16.43 x | 5.98 x | -64% | 16.43 x | 5.98 x | -64% | 16.43 x | 5.98 x | -64% |
| big: get | 3.76 s | 3.76 s | +0% | 3.95 s | 4.22 s | +7% | 6.02 s | 5.82 s | -3% |
| big: get, sent and received | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% |
| big: insert 1 KiB | 5.57 s | 2.95 s | -47% | 6.81 s | 3.35 s | -51% | 9.70 s | 5.06 s | -48% |
| big: insert 1 KiB, sent and received | 1,074 MB | 1.02 MB | -100% | 1,074 MB | 1.05 MB | -100% | 1,074 MB | 0.951 MB | -100% |
| big: publish | 4.86 s | 5.70 s | +17% | 5.94 s | 6.44 s | +8% | 8.12 s | 8.99 s | +11% |
| big: publish, sent and received | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% |
| big: range 1 MiB | 0.020 s | 0.025 s | +23% | 0.187 s | 0.175 s | -6% | 0.666 s | 0.618 s | -7% |
| big: range 1 MiB, sent and received | 2.14 MB | 2.04 MB | -5% | 2.14 MB | 1.87 MB | -12% | 2.14 MB | 1.65 MB | -23% |
| load: all x256 mixed | 2,891 /s | 3,963 /s | +37% | 2,624 /s | 3,193 /s | +22% | 2,692 /s | 2,765 /s | +3% |
| load: all x256 mixed, p99 | 1,576 ms | 417.6 ms | -73% | 822.8 ms | 270.9 ms | -67% | 166.3 ms | 168.2 ms | +1% |
| load: link x256 mixed | 1,746 /s | 2,386 /s | +37% | 1,578 /s | 1,913 /s | +21% | 1,615 /s | 1,653 /s | +2% |
| load: link x256 mixed, p99 | 123.8 ms | 124.8 ms | +1% | 154.6 ms | 141.7 ms | -8% | 204.5 ms | 187.1 ms | -9% |
| load: link x64 | 6,384 /s | 6,544 /s | +3% | 2,962 /s | 2,927 /s | -1% | 774.1 /s | 767.8 /s | -1% |
| load: link x64, p99 | 18.30 ms | 18 ms | -2% | 23.50 ms | 25.70 ms | +9% | 164.2 ms | 166.1 ms | +1% |
| load: publish x1 | 245.8 /s | 383.6 /s | +56% | 35.70 /s | 40.75 /s | +14% | 11.50 /s | 11.70 /s | +2% |
| load: publish x1, p99 | 7.40 ms | 5.10 ms | -31% | 32.30 ms | 26.45 ms | -18% | 169 ms | 165.8 ms | -2% |
| load: publish x256 mixed | 233.9 /s | 316.5 /s | +35% | 210.5 /s | 256.8 /s | +22% | 218.1 /s | 218.4 /s | +0% |
| load: publish x256 mixed, p99 | 304.6 ms | 196.1 ms | -36% | 282.6 ms | 195.5 ms | -31% | 220.6 ms | 181.8 ms | -18% |
| load: publish x64 | 1,037 /s | 1,886 /s | +82% | 744 /s | 1,606 /s | +116% | 693.4 /s | 686.6 /s | -1% |
| load: publish x64, p99 | 112.1 ms | 55.50 ms | -50% | 172.1 ms | 62.70 ms | -64% | 173.1 ms | 174.4 ms | +1% |
| load: unpin x256 mixed | 58.10 /s | 79.85 /s | +37% | 51.60 /s | 66.05 /s | +28% | 49.80 /s | 55.05 /s | +11% |
| load: unpin x256 mixed, p99 | 2,519 ms | 889 ms | -65% | 1,118 ms | 577.1 ms | -48% | 148.3 ms | 141.3 ms | -5% |
| panel: panel again, 100 pins | 84 ms | 81 ms | -4% | 107 ms | 113.5 ms | +6% | 166 ms | 165 ms | -1% |
| panel: panel again, 10000 pins | 98 ms | 93.50 ms | -5% | 113 ms | 120 ms | +6% | 177 ms | 172.5 ms | -3% |
| panel: shared link | 79.50 ms | 80 ms | +1% | 144.5 ms | 142 ms | -2% | 383 ms | 382.5 ms | -0% |
| panel: shared link, requests | 12 | 15 | +25% | 9 | 14 | +56% | 9 | 14 | +56% |
| panel: shared link, bytes | 319.0 kB | 189.7 kB | -41% | 120.1 kB | 122.8 kB | +2% | 120.1 kB | 113.4 kB | -6% |
| panel: sign in to rows, 100 pins | 175 ms | 178.5 ms | +2% | 405 ms | 403.5 ms | -0% | 1,074 ms | 1,070 ms | -0% |
| panel: sign in to rows, 100 pins, requests | 34 | 31 | -9% | 35 | 32 | -9% | 35 | 32 | -9% |
| panel: sign in to rows, 100 pins, bytes | 58.96 kB | 57.22 kB | -3% | 58.96 kB | 57.22 kB | -3% | 58.96 kB | 57.22 kB | -3% |
| panel: sign in to rows, 10000 pins | 236 ms | 208.5 ms | -12% | 455 ms | 439.5 ms | -3% | 1,123 ms | 1,126 ms | +0% |
| panel: sign in to rows, 10000 pins, requests | 36 | 31 | -14% | 37 | 32 | -14% | 37 | 32 | -14% |
| panel: sign in to rows, 10000 pins, bytes | 86.40 kB | 83.15 kB | -4% | 86.40 kB | 83.15 kB | -4% | 86.40 kB | 83.15 kB | -4% |
| panel: start page ready | 151.5 ms | 153.5 ms | +1% | 400.5 ms | 209 ms | -48% | 1,368 ms | 584 ms | -57% |
| panel: start page ready, requests | 16 | 16 | +0% | 16 | 16 | +0% | 16 | 16 | +0% |
| panel: start page ready, bytes | 2,095 kB | 819.7 kB | -61% | 2,095 kB | 819.7 kB | -61% | 2,095 kB | 819.7 kB | -61% |

### Blocks in MinIO

| | 0 ms: before | after |  | 20 ms: before | after |  | 80 ms: before | after |  |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| pins: get | 0.015 s | 0.013 s | -13% | 0.290 s | 0.289 s | -1% | 1.07 s | 1.07 s | +0% |
| pins: publish | 0.061 s | 0.052 s | -14% | 1.03 s | 0.802 s | -22% | 3.80 s | 2.91 s | -24% |
| go: clone | 5.98 s | 2.01 s | -66% | 28.16 s | 2.53 s | -91% | 100.8 s | 4.82 s | -95% |
| go: clone, sent and received | 165.7 MB | 41.56 MB | -75% | 165.7 MB | 41.56 MB | -75% | 165.7 MB | 41.57 MB | -75% |
| go: get | 3.53 s | 0.801 s | -77% | 26.62 s | 1.64 s | -94% | 98.98 s | 4.07 s | -96% |
| go: publish | 9.66 s | 3.78 s | -61% | 19.18 s | 5.63 s | -71% | 62.98 s | 10.67 s | -83% |
| go: stored | 165.0 MB | 40.85 MB | -75% | 165.0 MB | 40.85 MB | -75% | 165.0 MB | 40.86 MB | -75% |
| go: objects | 18,736 | 106 | -99% | 18,736 | 105.5 | -99% | 18,736 | 107 | -99% |
| go: update10 | 0.595 s | 0.526 s | -12% | 3.22 s | 2.23 s | -31% | 10.60 s | 6.85 s | -35% |
| go: update10, sent and received | 1.66 MB | 1.20 MB | -28% | 1.66 MB | 1.20 MB | -28% | 1.66 MB | 1.20 MB | -28% |
| flask: clone | 10.32 s | 4.37 s | -58% | 119.6 s | 7.50 s | -94% | 437.9 s | 21.09 s | -95% |
| flask: clone, sent and received | 232.9 MB | 108.2 MB | -54% | 232.9 MB | 108.2 MB | -54% | 232.9 MB | 108.2 MB | -54% |
| flask: git clone | 0.589 s | 0.611 s | +4% | 0.605 s | 0.633 s | +5% | 0.588 s | 0.593 s | +1% |
| flask: import | 32.41 s | 14.18 s | -56% | 280.6 s | 18.52 s | -93% | 1,005 s | 31.77 s | -97% |
| flask: import, sent and received | 210.4 MB | 78.26 MB | -63% | 210.4 MB | 78.26 MB | -63% | 217.6 MB | 78.26 MB | -64% |
| flask: shallow | 0.136 s | 0.126 s | -7% | 0.957 s | 0.859 s | -10% | 3.36 s | 2.65 s | -21% |
| flask: stored | 207.7 MB | 75.52 MB | -64% | 207.7 MB | 75.52 MB | -64% | 207.7 MB | 75.52 MB | -64% |
| flask: objects | 26,633 | 5,699 | -79% | 26,630 | 5,699 | -79% | 26,629 | 5,699 | -79% |
| flask: stored / git | 16.43 x | 5.98 x | -64% | 16.43 x | 5.98 x | -64% | 16.43 x | 5.98 x | -64% |
| big: get | 3.84 s | 3.93 s | +2% | 4.36 s | 4.60 s | +6% | 11.71 s | 11.29 s | -4% |
| big: get, sent and received | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% |
| big: insert 1 KiB | 7.00 s | 2.68 s | -62% | 9.09 s | 3.70 s | -59% | 12.53 s | 6.55 s | -48% |
| big: insert 1 KiB, sent and received | 1,074 MB | 1.04 MB | -100% | 1,074 MB | 1.09 MB | -100% | 1,074 MB | 0.978 MB | -100% |
| big: publish | 6.18 s | 6.90 s | +12% | 7.56 s | 8.07 s | +7% | 10.37 s | 11.11 s | +7% |
| big: publish, sent and received | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% |
| big: range 1 MiB | 0.026 s | 0.028 s | +10% | 0.297 s | 0.279 s | -6% | 1.08 s | 1.01 s | -7% |
| big: range 1 MiB, sent and received | 2.14 MB | 1.81 MB | -16% | 2.14 MB | 1.67 MB | -22% | 2.14 MB | 1.77 MB | -17% |
| load: all x256 mixed | 1,241 /s | 1,263 /s | +2% | 1,076 /s | 1,215 /s | +13% | 769.6 /s | 845.1 /s | +10% |
| load: all x256 mixed, p99 | 1,708 ms | 2,239 ms | +31% | 1,108 ms | 785.9 ms | -29% | 1,290 ms | 1,312 ms | +2% |
| load: link x256 mixed | 746.9 /s | 758.5 /s | +2% | 647 /s | 732.9 /s | +13% | 466.6 /s | 510.3 /s | +9% |
| load: link x256 mixed, p99 | 285.9 ms | 372.0 ms | +30% | 804.8 ms | 366.1 ms | -55% | 1,430 ms | 1,470 ms | +3% |
| load: link x64 | 2,065 /s | 2,029 /s | -2% | 744.8 /s | 749.5 /s | +1% | 191.6 /s | 191.9 /s | +0% |
| load: link x64, p99 | 61.25 ms | 62.20 ms | +2% | 148.9 ms | 137.9 ms | -7% | 537.2 ms | 531.7 ms | -1% |
| load: publish x1 | 117.3 /s | 195.4 /s | +67% | 8.60 /s | 14.35 /s | +67% | 2.50 /s | 4 /s | +60% |
| load: publish x1, p99 | 13.20 ms | 7.50 ms | -43% | 137.8 ms | 72.50 ms | -47% | 496 ms | 330.4 ms | -33% |
| load: publish x256 mixed | 96.60 /s | 100.2 /s | +4% | 87.85 /s | 92.50 /s | +5% | 59.70 /s | 65.30 /s | +9% |
| load: publish x256 mixed, p99 | 715.6 ms | 503.3 ms | -30% | 599.3 ms | 870.1 ms | +45% | 659.9 ms | 1,412 ms | +114% |
| load: publish x64 | 480.1 /s | 552.8 /s | +15% | 462.8 /s | 521.2 /s | +13% | 151.8 /s | 244.8 /s | +61% |
| load: publish x64, p99 | 290.7 ms | 257.1 ms | -12% | 239.1 ms | 224.4 ms | -6% | 617.5 ms | 496.1 ms | -20% |
| load: unpin x256 mixed | 23.95 /s | 24.35 /s | +2% | 21.45 /s | 24.25 /s | +13% | 17.40 /s | 16.70 /s | -4% |
| load: unpin x256 mixed, p99 | 4,736 ms | 5,183 ms | +9% | 1,793 ms | 1,122 ms | -37% | 453.5 ms | 446.4 ms | -2% |

## The designs as built

- **Compression** (layout 4). Each block alone, zstd level 9 with a fixed dictionary of 16,787 bytes, written by hand. The label that the seal authenticates says whether a block is compressed, so nothing shows but its size. A block that would not get smaller is
  the very block it was before. The C library is pinned to the version, and the browser runs the same C as WebAssembly. If a later release compressed differently, nothing would be unreadable; files that did not change would be stored once more at their pin's next publish, and the
  stored vectors fail before such a release goes out.
- **Cutting.** A rolling hash with a table from the file's own key finds candidates, a keyed function ranks them and moves each by up to 256 KiB. Pieces are 512 KiB to 1 MiB, 768 KiB on average. Their sizes are sealed.
- **Packs.** Blocks of up to 64 KiB that arrive in one request go into objects of up to 4 MiB, in the form of a CAR file. The index says where each one is; that row is what makes a block exist, so removing it takes effect at once.
  A pack with removed blocks is written again after a minute, and within an hour; a takedown does it before it answers. A store on local disk keeps one file for each block.
- **The write path.** Publishes and unpins that wait at the same moment go into one transaction, each with a savepoint of its own, and small files are flushed in groups. An answer still comes only after the flush.
- **Round trips.** `POST /api/v1/blocks` gives up to 128 blocks in one answer. The app, `kunai get` and the git helper use it where the server is itself the block address.
- **Histories.** The git helper seals and writes ahead of the network, and clones into several packs that are indexed while the rest arrives (D332 to D334).

## Each requirement, and what shows it

| Milestone 0 | What shows it |
| --- | --- |
| Three profiles, between client and server and between server and MinIO | `scripts/net-bench.sh`: a relay for each side that holds every byte back by half the round trip (D309). Samples in [docs/bench/session-12](../../../docs/bench/session-12) |
| Fuzzing `http` and `render` until 30 minutes are quiet, or three hours | Both ran the three hours: 10.9 and 4.6 million inputs, no crash, and still a new edge now and then ([docs/fuzzing.md](../../../docs/fuzzing.md#what-was-run)) |

| A: compression | Test |
| --- | --- |
| Smaller, or left as it was; which one is inside the seal only | `text_gets_smaller_and_noise_stays_as_it_was`, `folders_get_smaller_and_split_where_they_did` |
| The same bytes on every machine | Vectors `layout_4_blocks`, checked by a second implementation (`vectors/check_v4.py`); `kept_memory_gives_the_bytes_that_new_memory_gives` |
| Old content readable, and its blocks used again | `what_an_older_kunai_stored_is_used_again`, `large_files_of_before_are_read_and_resealed` |
| A switch for each pin | `compression_is_a_switch_of_each_pin`, `the_account_pin_is_never_compressed` |
| A range reads only its blocks | `a_range_reads_only_its_blocks` |
| A block cannot open to more than a block | `a_frame_cannot_grow_past_a_block` |
| An unchanged file keeps its blocks | `unchanged_files_at_unchanged_paths_keep_their_blocks`, `a_history_is_sealed_as_its_files_are` |

| B: cutting | Test |
| --- | --- |
| An insertion changes the pieces near it | `an_insertion_changes_the_pieces_near_it`, `an_insertion_keeps_the_blocks_after_it` |
| Places depend on a key, and sizes say nothing | `another_key_cuts_elsewhere`, `sizes_are_spread_evenly`, `a_large_file_says_nothing_of_itself_in_the_clear` |
| The same cuts however the work is shared out | `parts_give_the_same_cuts`, `four_places_at_once_see_what_one_sees`, vectors `layout_4_cuts` |
| Flat memory, resume, round trips through git | `crates/kunai-cli/tests/big.rs` and `git.rs`, as before; the server's: `large_uploads_leave_no_memory_behind` |

| C: packs | Test |
| --- | --- |
| Each block by its hash, for our clients and a stranger's node | `small_blocks_share_an_object_and_nobody_can_tell`, `packed_blocks_are_read_where_the_store_alone_is_public`, `scripts/stranger.sh` with Kubo and packs |
| A removed block is gone at once, its bytes within the hour | `what_is_removed_leaves_its_pack`, `a_running_server_rewrites_a_pack_that_waited`, the alert `KunaiPacksWait` |
| Backup, restore, `fsck`, the hourly check | `a_backup_goes_into_either_kind_of_store_and_an_index_is_found_again`, `fsck_knows_packs` |
| A kill at any step | `a_kill_at_any_step_loses_nothing`, `a_pack_that_was_never_finished_goes` |

| D: the write path | Test |
| --- | --- |
| Nobody is told before the disk has it | `nobody_is_told_before_the_disk_has_it`, `nobody_is_told_of_what_was_lost`; session 11's `durable.rs` passes unchanged but for one test added |
| One publish's error is its own | `each_job_stands_and_falls_alone`, `a_group_is_written_and_a_failure_is_its_own` |

| E: round trips | Test |
| --- | --- |
| Many blocks in one request, and each still alone | `several_blocks_in_one_request`, `many_at_once_and_the_rest_singly`, `s12-together.cjs` |
| The first load | `pages_name_their_modules`, `the_apps_files_are_sent_small` |
| A history out of and into a far store | `a_history_arrives_with_few_questions_to_the_store`, `a_history_leaves_a_far_store_in_few_round_trips` |

## What was found on the way

- **A push of a history into a far store asked one question after the other** (D338), for the check, the records and the stream back. Only the full measurement at 80 ms showed it. The import went from 899 s to 31.8 s.
- **One reader who stopped reading could hold up all who wanted a block of the same pack,** for up to 30 s. It was made in milestone C, and a test for the point above found it.
- **The server kept memory that it no longer used,** more the more was uploaded: 370 MiB after 3 GiB, since milestone D. The memory column of the last measurement showed it, no test did. Now one does (`large_uploads_leave_no_memory_behind`, D339).
- **The index's log could reach 32 MiB,** since milestone D, when uploads and not publishes filled it (`the_log_stays_short_whoever_writes`, D340). `big-load.sh` found it.
- **`kunai pins --rebuild` on 10,000 pins did not end in six minutes** (D327): it looked for a number that it had. Now it takes some seconds.
- **A failed `fsync` ends the server** (D319). After one, Linux may say that lost pages were written.
- **The gateway test for removed blocks was a race** in the test: 5 of 144 runs failed on a busy machine, none of 300 since.

## Verified only offline

Distance is a relay on one machine: it holds bytes back and loses none, has no jitter and no limit on bandwidth. So these times are a lower bound for a real network of that distance. MinIO stood in for S3 and R2, Kubo ran in containers without the public network, and
the CDN rule was run in Caddy, not at a CDN. Chromium was the only browser.

## Checks that were changed, and why

- **Expected blocks and sizes of new content:** `size_caps` and `rule_tree` in `vectors.rs`, for layout 4. The vectors of the older layouts are unchanged and still read.
- **`big.rs`:** the file of 64 GiB, and `a_large_file_with_a_history`, whose bound counts pieces of 768 KiB on average where it had 1 MiB.
- **`direct.rs`** works out where pieces end with the pin's key, since they no longer end at each MiB.
- **Test data that compressed** was replaced by noise where a test is about sizes and limits (abuse, transfer, repos, e2e, data, git).
- **`what_a_pin_has_no_room_for…`** in `transfer.rs` sets the announced sizes itself; the `fsck` test in `data.rs` looks for blocks over 500,000 bytes, not a full MiB.
- **`versions_cost_what_changed`** counts a pack as one write (3, not 6) where packs are on, and one more delete.
- **Tests that look into the store** open it with its index (`Store::open_for_tests`), and damage a block through `damage_for_tests`, since it may lie in a pack. The e2e test with an old index names only the files that changed.
- **`removed_blocks_leave_the_store_before_the_purge`** waits for the purges of the unpin before it (the race above).
- **Browser tests:** `s7-panel` leaves the new `POST /api/v1/blocks` out when it counts what was posted; `s7-rekey` uses random digits and expects the message "up to 5.x MB is uploaded again"; `s8-blocks` uses random bytes, counts parallel requests by the browser's own clock,
  and tells apart a large block missing at the address, which the server never gives, from a small one, which it does.
- **`check-app`** accepts `modulepreload` lines, for scripts of the signed release with their hashes alone; the integrity test covers them.
- **`scripts/m6-e2e.sh`** failed for one link in 64, whose ID begins with "-": `basename` took it for an option.
- **`free_plan_refuses_the_scale_repository`** uploads the large files too (see the scale scripts above).
- **`scripts/stranger.sh`** adds 40 small files, and runs once with packs.

## What did not work as these instructions assumed

- **"A failing test first" was not kept everywhere.** Packs, the write path and `POST /api/v1/blocks` were built from the written design, and their tests came with the code. Their tests were then checked by breaking the code on purpose, which is weaker.
- **The baseline was not measured again in full after each milestone,** but for the parts the milestone was about. The table compares the start with the end.
- **The target for flask's size needs the dictionary:** without it the best was 6.14 times, at a level too slow to use.
- **The app has no switch for compression;** the CLI has it, and the app keeps to it (D324).
- **Batching the index was not what publishes were waiting for** (D320, D328): the store's flushes were at least half. Both had to change, and what remains are four flushes one after the other.
- **The panel was under a second before,** and is no faster now: 32 requests where there were 37, in the same time. It opens in steps that wait for each other, and saving requests inside a step saves nothing at six connections. What got faster is the first load.
- **A shared link's content shows no sooner than before** (142 ms at 20 ms). It needs 14 requests where it needed 9, as scripts are now asked for ahead, with the same 120 kB before the content; the whole page is 0.84 MB where it was 2.12 MB. The start page is ready in about half the time.
  The WebAssembly and the editor were already loaded only when needed (D260).

## What this says about the things not started

- **Differences between versions.** Of the 6 times git's size, a third is trees and version records, which are not text and hardly compress; the rest is each version of a file stored whole. Only differences would get below that, and then a removed version lives on in the next one, a link to
  one version has to open another, and an unchanged file can no longer be told by its hash.
- **Uploads straight to the store.** At a distance the upload now waits for the client's own link. The server's check of each hash and the packing both need the bytes on the server; an upload straight to the store would bring back one object for each small file.
- **A second server or another database.** Transactions are no longer the limit, flushes are. A second server writing to the same kind of disk would wait for the same four.
- **Deployment.** The order of the upgrade matters now: clients, then server; the CDN rule before packs.
- **Seed rotation.** The cutting key comes from the file's key, so a new seed cuts large files anew and uploads them once more. A re-key keeps the cuts until the file next changes.
- **A second writer.** Whoever writes needs the file's key to cut as the owner does, and has to be told whether the pin compresses, which is in the owner's note today. And a second writer is exactly who the size attack needs.
- **Pull requests.** The same: a stranger's text beside a secret in one file, merged many times. Compression should be off for a pin that takes them, or the default thought over again.
