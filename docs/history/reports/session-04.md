# Kunai iteration 2, session 4: Kubo off the request path

Publish, update, revoke, unpin and deny now answer from kunai's own store and
index and never wait for Kubo. Kubo follows through a durable queue, and
deletes removed blocks by garbage collection instead of one by one. Unpinning a
200-file repository on a node with 100 of them went from 5.2 s, and 37 s until Kubo
was done, to 0.13 s and 0.27 s. The multi-second push stalls are gone. `git push` to
a public pin is scanned for secrets, and staging no longer slows
down as a pin's upload grows.

**All numbers are loopback numbers** on one 4-CPU cloud machine with Kubo
offline. No record format, encoding rule or link format changed. Choices are D122
to D127 in [DECISIONS.md](../../../DECISIONS.md), full numbers in
[docs/performance.md](../../../docs/performance.md), samples in [docs/bench](../../../docs/bench).

## What removal promises now

- **The instance:** removed content is refused as soon as the request has answered, as before.
- **The instance's IPFS node:** within the ceiling, one hour by default, as long as
  Kubo is up and answering. `kunai-server collect` does it at once, for takedowns.
- **Everyone else:** copies others have already fetched, and the provider records
  on the IPFS network, are outside kunai's control.

The same words are in SPEC.md ("Kubo follows") and docs/self-hosting.md
("Removing content").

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

`scripts/verify.sh s4` runs only this session's gate.

**Final checks, on the final code:**

- `scripts/verify.sh all` passes: every gate, no failed test, 27 minutes.
- `scripts/scale-test.sh` passes: 10,000 files and 21 versions through real Kubo, first publish
  2.4 s, `kunai get` 1.1 s (session 3: 4.5 s and 1.5 s).
- `scripts/git-scale-test.sh` passes: clone 7.0 s, push of one commit 0.19 s, push of
  ten 0.52 s (session 3: 7.9 s, 0.25 s and 0.70 s).

It took four runs of `verify.sh all` to get there. None of the failures was in the product:

- Two test servers got the same port: a test let go of the port it had picked before its server took it.
- An edit of mine broke the clean-up function of `scripts/m7-compose.sh`.
- Docker Hub refused the base images (429, too many requests). They arrived on a later try.

The scale test failed once too: it counted store reads while the import before was still running. It now
waits, and counts the import with the version it belongs to. Existing tests that expected Kubo to be done when a
request answers now wait for the queue, or force a collection. One limit was raised: a small publish may
now read 14 blocks from the store instead of 12, because the import reads the two new records back. The check that
Kubo deletions survive a kill moved from `repos.rs` to `kubo_queue.rs`.

## What changed, and the command that shows it

| Part | What | Command |
| --- | --- | --- |
| 1 | With Kubo down, paused or slow every write succeeds and answers quickly, and Kubo ends up right once it is back. Tried through a proxy that drops, holds or delays calls, and with a real container stopped and paused | `scripts/kubo-away.sh`, `cargo test -p kunai-server --test kubo_queue` |
| 1 | The real server is killed with SIGKILL before and after every Kubo call of a queued operation (56 points) and started again; nothing is lost | same test, `a_kill_at_any_step` |
| 1 | `/healthz` shows the queue's depth and the age of its oldest entry | `scripts/kubo-away.sh` |
| 2 | A removal only unpins. Collections run with a minimum gap (10 min) and a ceiling (1 h), both configurable, and never while an import is half done. Publishes racing collections lose no block | `kubo_queue` tests `racing`, `ceiling`, `force` |
| 2 | `/healthz` shows the last collection and the oldest removal not collected | same |
| 3 | Measurements, below | `scripts/bench/unpin_cost.py`, `scripts/bench.sh` |
| Fix | A push to a public pin scans every new or changed file of every commit before anything is sent, and names file, line and rule. `KUNAI_ALLOW_SECRETS=1` overrides | `cargo test -p git-remote-kunai --test git -- a_secret` |
| Fix | What a staging request costs hardly depends on how much is staged (5 ms with nothing, 9 ms with 80,000 blocks) | `cargo test --release -p kunai-server --test staging` |

Each had a failing test first, except the index upgrade, whose test came after the code. An existing index is upgraded in place (schema 4), and what the old
server still owed Kubo moves into the queue.

## Numbers

**Unpin of a 200-file repository**, old and new code back to back, medians of three:

| Pinned repositories on the node | Before: answer | Kubo done | Now: answer | Now: gone from Kubo |
| ---: | ---: | ---: | ---: | ---: |
| 20 | 5.38 s | 7.50 s | 0.11 s | 0.12 s |
| 100 | 5.23 s | 37.5 s | 0.13 s | 0.27 s |

"Gone from Kubo" is with the minimum gap set to 0. By default the collection
comes up to ten minutes after the one before.

**A collection**, beside the old way:

| Node | Collection | `block/rm`, 1 block | 100 blocks |
| --- | ---: | ---: | ---: |
| 20 repositories, 4,261 blocks | 0.05–0.12 s | 0.04 s | 3.1–3.2 s |
| 100 repositories, 21,343 blocks | 0.20–0.25 s | 0.17 s | 16.1 s |

It blocks Kubo's `pin/add` and `pin/rm` for its whole length (0.16 to 0.24 s
on the larger node, 0.01 to 0.02 s when idle). `block/put`, `block/get` and `pin/ls`
go on.

**Push stalls: gone.** Forty pushes of ten commits to the medium repository,
back to back:

| Code | Median | Slowest |
| --- | ---: | ---: |
| Before | 0.55 s | 38.4 s (another took 35.5 s) |
| Now | 0.49 s | 0.63 s |
| Now, collecting as often as possible (14 collections, up to 2.0 s each) | 0.49 s | 0.70 s |

**Medium benchmark**, public pin by stream: first publish 6.79 → 4.66 s, `kunai update`
0.88 → 0.64 s, `git push` of ten files 0.37 → 0.31 s, clone 4.22 → 3.97 s. git
itself pushed 16% faster in this series, so part of that is the machine. Kubo has a first
publish of this repository 2.1 to 2.7 s after the answer.

**Staging.** The inference was right. With 80,000 blocks staged a request took 122 ms, of which 116 ms
went into adding them up; now 9 ms, against 5 ms with nothing staged. First publish of the large
repository one batch at a time: 67.3 → 20.5 s (public), 70.3 → 19.3 s (private).
About 36 s of that is this fix, and about 10 s is no longer waiting for Kubo.

## The target missed in part

| Target | Result | |
| --- | --- | --- |
| Server work per publish proportional to the change | Ten changed files in the medium repository: 0.13 s of server CPU and 0.05 s in Kubo calls. The deletion a publish leaves behind is now one `pin/rm` | **Met in full, per publish** |

One cost still grows with the node: a collection walks everything pinned. It
is not per publish. However many publishes there are, it runs at most once per ten minutes
by default, and no request waits for it.

## What turned out differently from the instructions

- **Session 3 understated the stalls.** It reported a slowest push of 7.8 s out of five. Over forty,
  the same code reached 38 s, because the deletions pile up.
- **A collection does not stop `block/put`.** So a block that is imported but not yet pinned really
  can be collected. The lock between imports and collections is needed, not a precaution.
- **A denied block inside a repository never left Kubo**, before this session too: the
  repository's own pin kept it. Now the versions that hold it are unpinned in Kubo (D125).
  kunai still serves their other files; the IPFS node no longer has those versions as a whole.
- **An online Kubo does not fail on a missing block, it searches for it.** A pin of an incomplete
  tree therefore times out. kunai then imports the whole tree again (D123).
- **The secret scan can refuse a push over an old finding.** It scans every changed file, as asked. The
  benchmark appended a line to a Go test file that has long held a test password in a URL, and the push was
  refused. The CLI has the same rule and is stricter: it scans every file, changed or not.

## Stubbed or incomplete

- `/healthz` answers 503 while Kubo is down, as before, although kunai now works without it. Do not
  let a load balancer take the instance out on that alone.
- The ceiling does not hold while Kubo is down, or while it is still busy with one very slow operation.
- Everything unpinned on the Kubo node goes in a collection. The node must be kunai's alone, with Kubo's
  own `--enable-gc` off.
- Commit messages, author lines, file names and symlink targets are not scanned for secrets, in the helper or the CLI.
- `kunai update` still reads the whole directory. `kunai get` one block at a time was not looked at.
- How long a very long queue (Kubo down for a day on a busy instance) takes to work off was not measured.
- Collections were timed up to the size of the medium repository. For larger nodes the growth is known, the time is not.

## Verified only offline

- Every number and test here: no real network, no TLS, no public gateway, no cloud object store.
- **IPNS puts** went to an offline Kubo, where they take milliseconds. That they take long on the
  public network and hold nothing up was tested only with artificial delays.
- **The behaviour of an online Kubo** on missing blocks was seen on one online node with no peers.
- That a collected block can no longer be fetched was checked on the node itself, not from another peer.
- That provider records live on for a while after removal is how IPFS works; it was not observed.
- Cloudflare purging was not exercised against Cloudflare.

## What this says about the things not started

- **Serving IPFS from kunai's own store:** no write needs Kubo any more. What remains of it is the second copy
  (231 of 516 MB for the public medium pin after all operations), 4 to 5 s of CPU for a medium first publish, and the collections. kunai's index already
  knows exactly which blocks may be served. A server reading the store directly would make removal from the IPFS
  node immediate, so no ceiling, and could refuse one denied block instead of a whole version.
- **Replacing Kubo** would still need the DHT, provider records and IPNS puts. Those are now separate from
  the rest: one kind of queue entry, plus the republish cycle.
- **Delta compression and formats:** nothing here needed a format change, and nothing learned argues for one.

## What you need to do by hand

- After upgrading, watch `kubo_queue.oldest_secs` and `kubo_gc.oldest_removal_secs` in `/healthz` on a real
  server for a day. Neither should keep growing.
- Decide whether an hour is the right ceiling for your instance (`KUNAI_KUBO_GC_CEILING_SECS`).
- Fetch an unpinned block from another IPFS node before and after a collection.
- Decide whether `/healthz` should stay at 503 when only Kubo is down.
- What sessions 1 to 3 left for a real network still applies.
