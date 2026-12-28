# Kunai iteration 2, session 3: bulk transfer and benchmarks

Cloning, publishing and updating a real repository through kunai is now
measured beside git, before and after, on three GitHub repositories. On the
medium one (golang/go: 16,818 files, 162 MB) a clone takes 1.4 times what
`git clone --depth 1` takes, and publishing a ten-file change takes under a
second. The first publish still takes 3.7 times as long as a `git push`, and
12.4 times as long on the large repository. Removing content gets slower with
everything the node has pinned; that is the finding to act on first.

**All of these are loopback numbers**, on one 4-CPU cloud machine. Nothing was
switched off to get them: signatures, block and git ID checks and encryption
ran every time, and so did the secret scan for public pins (with
`--allow-secrets`, since the repositories hold test keys: it scans everything,
and its findings do not stop the publish). Rate and plan limits were raised by
configuration, and their cost was measured separately.

No record format, encoding rule or link format changed. Choices are D106 to
D121 in [DECISIONS.md](../../../DECISIONS.md), full tables in
[docs/performance.md](../../../docs/performance.md), every sample in
[docs/bench](../../../docs/bench).

## How to check it

```bash
scripts/setup.sh
```

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/verify.sh all
```

```bash
scripts/bench.sh my-run small medium
```

`scripts/verify.sh s3` runs only this session's gate; the scale tests are
`scripts/scale-test.sh` and `scripts/git-scale-test.sh`.

**Final checks, on the final code (after the `TCP_NODELAY` and Kubo deletion
changes):**

- `scripts/verify.sh all` passes: every gate, no failed test, 18 minutes.
- `scripts/scale-test.sh` passes: 10,000 files and 21 versions through real Kubo,
  first publish 4.5 s, `kunai get` 1.5 s (session 1: 7.4 s and 5.2 s).
- `scripts/git-scale-test.sh` passes: clone 7.9 s, push of one commit 0.25 s, push of
  ten 0.70 s (session 2: 8.65 s, 0.52 s and 0.96 s).

It took four runs of `verify.sh all` to get there, and the scale test also failed
once. Each failure was traced to a test, not the product: an assumed-free pin index;
two tests that expected Kubo to be cleaned up at once, which D119 changed; and a
search for the three letters "sub" in 2 MB of ciphertext, which chance alone finds
in one run of eight. No check was removed. Details are in D106.

## Headline numbers

Medians in seconds; five runs, three for the large repository. "Before" is the
code at the start of the optimization work, one request per block. "Now" is
the final code with streams, the default.

| Repository | Operation | git | Public: before | now | Private: before | now |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Small | First publish | 0.08 | 1.05 | 0.22 | 0.21 | 0.19 |
| Small | `kunai update`, 10 files changed | 0.06 | 0.85 | 0.09 | 0.08 | 0.08 |
| Small | `git push`, 10 files changed | 0.06 | 0.11 | 0.09 | 0.11 | 0.10 |
| Small | `git clone` | 0.09 | 0.14 | 0.11 | 0.14 | 0.12 |
| Small | `git fetch`, 10 files changed | 0.05 | 0.04 | 0.04 | 0.05 | 0.05 |
| Small | `kunai get` |  | 0.19 | 0.04 | 0.16 | 0.04 |
| Medium | First publish | 1.83 | 87.6 | 6.79 | 12.7 | 5.78 |
| Medium | `kunai update`, 10 files changed | 0.11 | 74.9 | 0.88 | 0.97 | 0.56 |
| Medium | `git push`, 10 files changed | 0.11 | 1.13 | 0.37 | 1.14 | 0.42 |
| Medium | `git clone` | 3.04 | 6.47 | 4.22 | 6.89 | 3.91 |
| Medium | `git fetch`, 10 files changed | 0.10 | 0.19 | 0.09 | 0.19 | 0.09 |
| Medium | `kunai get` |  | 13.6 | 1.85 | 13.8 | 1.69 |
| Large | First publish | 2.25 | 213 | 26.9 | 85.2 | 28.0 |
| Large | `kunai update`, 10 files changed | 0.11 | 126 | 1.54 | 1.84 | 1.18 |
| Large | `git push`, 10 files changed | 0.11 | 3.11 | 0.73 | 3.64 | 0.71 |
| Large | `git clone` | 4.89 | 16.3 | 7.35 | 16.4 | 7.98 |
| Large | `git fetch`, 10 files changed | 0.12 | 0.30 | 0.13 | 0.29 | 0.14 |
| Large | `kunai get` |  | 38.8 | 4.22 | 40.6 | 5.13 |

## Targets

| Target (medium repository) | Result | |
| --- | --- | --- |
| Clone by stream within 3 times `git clone --depth 1` | 4.22 s public, 3.91 s private, against 3.04 s: 1.4 and 1.3 times | Met |
| Publish after a 10-file change under 2 s | `kunai update` 0.88 s public, 0.56 s private; `git push` 0.37 and 0.42 s | Met |
| Directory listing under 50 ms at the 95th percentile | 7.3 ms public, 20.1 ms private | Met |
| Server work per publish proportional to the change | The publish itself: yes, 0.22 s of server CPU for ten files on the medium repository, 0.26 s on the large one. The deletion it leaves behind: **no** | **Missed in part** |

The missed part: each publish replaces the pin's head record, and deleting the
old one makes Kubo walk every pinned tree on the node. This session moved
that walk out of the publish and into the background, which hides it from the
publisher but does not remove it.

Not targets, but far from git: the first publish, disk use (11 times git's
repository on the medium one), and `git push` of ten changed files (4.0 times on the medium repository).

## What works, and the command that shows it

| Milestone | What | Command |
| --- | --- | --- |
| 0 | A new pin from `git push` is private unless `KUNAI_PUBLIC=1`; the push prints the visibility and, for a private pin, how to get its share link (`kunai link`). A push works after the latest version was removed, built on the real latest version. Every 429 carries `Retry-After`, honoured by the CLI and the git helper. Each fix had a failing test first | `scripts/verify.sh s3` (first step) |
| A | The harness: nine operations, public and private, against git over HTTP, with server CPU, memory, requests and time in Kubo | `scripts/bench.sh my-run small` |
| B | `GET <version link>/car`: one version as a CAR stream, optionally only what differs from a version the client has; zstd for public pins; private pins stream ciphertext. The CLI and git helper verify each block as it arrives and fall back to single requests. Also tested from Kubo's own gateway, offline | `scripts/verify.sh s3` (second step) |
| C | `POST /api/v1/stage/car` takes many blocks in one signed request; a batch publish commits up to 100 versions with one head record and one IPNS record, all or nothing, each chaining from the current head. `git push` of several commits uses both | `scripts/verify.sh s3` (second step) |
| D | The fixes listed in docs/performance.md, and deletions that survive a killed server | `scripts/verify.sh s3` (third step), `cargo test -p kunai-core scan` |
| E | docs/performance.md | `python3 -I scripts/bench/tables.py times --labels baseline,after-bc,after-d` |

## Questions from the review

**Does the new secret scanner find everything the old one found?** The rules
did not change. The scanner now runs a rule's pattern only on lines that hold
one of that rule's fixed strings, so the one thing that could go wrong is a
match without such a string. Three checks:

- `literals_miss_nothing_generated_from_every_rule` parses every rule's own
  pattern and generates 50 to 100 matches from it. It requires that each holds a
  fixed string of its rule, and that old and new scans agree on the text and
  on altered copies of it. A pattern using syntax the generator does not know fails
  the test, so a new rule cannot slip past. Breaking one rule's string on purpose
  made it fail.
- The real old scanner, built from `b36c7b6`, and the new one gave the same 26
  findings on all 82,628 files of the three repositories. CPU time went from 193
  s to 1.8 s.
- The earlier fixture test still runs.

This is strong evidence over generated input, not a proof.

**Does `kunai update` scan only changed files?** No. It reads and hashes the
whole directory and, for a public pin, scans all of it. With ten changed files:
0.88 s for the medium repository's public pin and 0.56 s for a private one (1.54 s and 1.18 s for the large). Only changed blocks are uploaded. Scanning only changed files needs a
local cache, listed in docs/performance.md. `git push` does read only what
changed, but **it never scans for secrets**, also for a public pin. That was
so before this session and was not changed; see the decisions below.

**Does a pending head-record delete survive a restart?** Yes, after a fix.
Checking it showed a gap: a server killed between taking a block off its queue
and Kubo's answer left the block pinned in Kubo with nothing recording it. The
hand-over between the two queues is now one transaction, and both are worked off
at start. `pending_deletes_survive_a_restart` kills the real binary with
SIGKILL while deletes are pending in each queue, starts it again, and checks that the
blocks leave Kubo. Without the retry at start the test fails.

**How does the cost of an unpin grow?** In proportion to the pins on the node
times the blocks removed. Kubo walks all pins once per block:

| Pinned repositories on the node | Before: answer | Now: answer | Now: Kubo done |
| ---: | ---: | ---: | ---: |
| 20 | 5.9 s | 5.2 s | 7.0 s |
| 100 | 55.0 s | 7.1 s | 32.7 s |

An unpin on a full node could outlast the client's 60 second limit; the old
code did so with 200 pins. Now it deletes for about five seconds, answers, and
finishes in the background. kunai stops serving the version at once either
way. By extrapolation, not measured: deleting the medium repository from a
node with 1,000 pins of 200 files each would take Kubo about seven hours.

## Stubbed or incomplete

- The cost of deletion in Kubo, above. A publish that needs to pin while Kubo
  walks waits for it: one push of ten commits to the medium repository took
  7.8 s against a median of 0.62 s, while one `block/rm` ran for 8.1 s. On a node with many pins this could reach the 15 second limit and refuse a publish
  with 503. That was not tested.
- `kunai get` one block at a time, now only the fallback, may be slower than before. In the tables the large repository went from 38.8 s to 52.7 s. Run back to back, the old code took 43.4 s and the new 48.0 s for a public pin, 46.8 s and 54.0 s for a private one: 11% and 15% slower. That route makes a request per block and varied a lot between runs (a private medium pin took 11.1 s in one series and 20.1 s in the next), so this could be the machine or the code. The cause was not looked for.
- Blocks Kubo refuses to delete are retried one at a time, inside the unpin, so
  an unpin can take longer than the five seconds it aims for.
- A first publish of the large repository by single batches, now only the
  fallback, takes 69 s against 27 s by stream. A likely cause, read from the code
  and not measured, is that each request counts everything the pin has staged.
- The large repository has 65,577 files and does not fit the pro plan
  (50,000); the medium one does not fit the free plan.

## Verified only offline

- Every number and test here. No real network, no TLS, no public IPFS gateway,
  no cloud object store. Kubo ran offline in Docker, and its gateway held the
  blocks because the local instance had put them there.
- The latency of opening a repository page was measured with HTTP requests, not
  in a browser.

## Departures and choices (see DECISIONS.md)

- Rate and plan limits were raised for the benchmark (D110) and measured at
  their defaults separately.
- `after-bc` for the large repository was measured with streams only: with
  the old scanner its per-block run would repeat the baseline's.
- The baseline's "push of ten commits" was added to the harness later and
  run on the baseline code then.
- The small and medium repositories were measured again after the last code
  change, after a reboot, on what was then a slower machine (the first series had a
  medium clone at 3.7 s and a publish at 6.3 s; the reported ones are 4.2 s and
  6.8 s). The slower numbers are reported, because they are of the final code.
- A replaced head record is now deleted up to a minute after the publish
  instead of before it answers, a change to D21 (D119).
- Every push of commits made on top of a version older than a removed latest
  one gets new commit IDs, because a commit ID includes its parent (D108).
- Five tests were corrected, one at the preflight and four at the end (D106).

## What you need to do by hand

- **Repeat the benchmark on a real server and network.** Install kunai there with
  the benchmark's limits (D110, `scripts/bench/bench.py` holds them), then from
  another machine:

```bash
KUNAI_BENCH_ARGS="--instance https://your-server" scripts/bench.sh real small medium
```

- Clone a public pin through a public IPFS gateway, with no kunai server
  involved (`KUNAI_GATEWAY`).
- Open a large repository in a phone browser.
- **Decide how to delete from Kubo** (decided and done in session 4). I suggest relying on Kubo's own garbage
  collection instead of `block/rm`: publishes and unpins then never wait for a walk.
  The price is that removed bytes stay fetchable from Kubo by CID until the
  next collection, which matters for content removed on purpose.
- Decide whether `git push` to a public pin should scan for secrets (it does since session 4).
- Everything under "What you need to do by hand" for the sessions below still
  applies.
