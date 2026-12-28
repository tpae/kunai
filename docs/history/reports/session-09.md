# Kunai iteration 2, session 9: production hardening

kunai can now be put in front of strangers to try, and nobody has done so yet. This session added no feature for a reader or a
writer. It added limits, tools for the operator, migrations, backup and restore, measurements, and a list of what is left.
**Start with [docs/production-readiness.md](../../../docs/production-readiness.md):** every known gap with its status, and the ten
things most likely to hurt in the first month. Branch `claude/vibrant-goldberg-u165s5`, from the end of session 8. No protocol or
record format changed. Choices are D227 to D263 in [DECISIONS.md](../../../DECISIONS.md).

## After the session: the new frame is merged

The branch `claude/local-ui-and-setup` (PR #3: one sidebar, a search box over the page, dropped files, `scripts/local.sh`) is merged
with this session's work, and its pictures in `docs/screens` are new. Two things were found on the way:

- `kunai links | head` could end in a panic message. It ends quietly now (D264; `cli`: `a_reader_that_leaves_ends_the_command_quietly`,
  seen failing first).
- Tests that start a server could take another process's listener for it (D265). Only tests were affected.

Every gate passed on Linux, and not as one run of `verify.sh all`: all but s9 on `67095b2`, where s9 failed on the second point.
That was fixed in `3ee1618`, which changes only code that tests use, and there lint, debug, s4, s6 and s9 passed. CI has checked none of it.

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

`scripts/verify.sh s9` runs only this session's gate. `verify.sh` needs Docker, Node, Playwright and Go.

**Result:** `verify all: passed`, on commit `e666e6f`, the last one with code (Linux, 70 minutes, 529 checks, none
skipped). Seven earlier runs of it did not get there. I stopped three to fix something that CI had found; four
stopped at a failure: a full disk of this machine, two tests that failed now and then, and a defect of the app (a second click
that was forgotten). Three
things were particular to this machine: the server under test took pins until its disk was 99% full, not 90%; MinIO was a binary
and not the Docker image; `big.localhost` was in `/etc/hosts`.

**CI:** no run was green from end to end, and **CI does not run now.** GitHub refuses to start jobs until the account's payment or
spending limit is settled. I used about 3,100 minutes this session, 300 for each full run. The last run that started (`0c56f1d`)
passed 24 of 25 jobs, and the 25th, the release tests, had passed on the four runs before it. The commits since then
passed on Linux here and not in CI.

## What the numbers say

One server with 4 cores, which also ran the clients, on loopback, local blocks, offline Kubo. All tables: [docs/scaling.md](../../../docs/performance.md).

- **The first thing to give out is the one writer of the database:** about 780 publishes a second (620 before). Link reads reach 5,400 a second (2,600 before).
- **50 million held blocks** make a 24 GiB index. Reads do not feel it, writes halve.
- **Kubo takes about 300 versions a second.** A million versions took 58 minutes, and Kubo then used 2.4 GiB of memory.
- **Republishing 100,000 IPNS records** takes 28 s offline. On the public DHT it may be the first real limit; nobody has measured it.
- **5,000 commits** clone in 10.8 s and push at the same rate, all linear. A shallow clone is not needed.
- **An unpin is slow on a saturated server:** half take over 0.9 s with 256 clients at once. Up to 64 clients, 95 of 100 take under 0.11 s.
- **The app's 120 MB are Chromium's:** an empty page takes 90 MB. `/pins` and `/about` went down by 5 to 7 MB, the editor by nothing.

## Each requirement, and what shows it

`abuse`, `hostile`, `data`, `operator`, `check`, `repos` are test files of `kunai-server`; `big`, `waiting`, `git` and `cli-hostile` (its `hostile`) of `kunai-cli`.

| Requirement | Shown by |
| --- | --- |
| **0** Memory of the CLI is measured on Linux, and still catches a regression | `big`: `the_measurement_sees_the_child_and_not_the_test`, and the two tests that failed. With a CLI made to hold the file whole they fail |
| Kill-point tests are skipped by name in release | `verify.sh release`: ignored, with the reason (D228) |
| The CLI says that it waits, and gives up | `waiting` |
| Failed purges are retried from a durable queue; `/healthz` shows them | `operator`: `a_failed_purge_is_kept_and_sent_later`, `a_refused_url_does_not_hold_up_the_rest` |
| `/healthz` tells the public two things | `operator`: `healthz_tells_the_public_two_things` |
| **A** CI, split into fast and slow | `.github/workflows/ci.yml`: one job for each gate of `verify.sh` |
| `cargo audit`, `cargo deny`, clippy, fmt | `verify.sh deps`, `verify.sh lint`; the policy is [docs/dependencies.md](../../../docs/dependencies.md) |
| **B** Threat model, reviewer's brief, SECURITY.md | [threat-model](../../../docs/threat-model.md), [crypto-review-brief](../../../docs/crypto-review-brief.md) (its vectors are run by the tests), [SECURITY.md](../../../SECURITY.md) |
| Every route: who may call, replay, skew, sizes, time, slow senders | `hostile` (16 tests) |
| Names and words from a server or a pin | `cli-hostile` (3 tests) |
| Forwarding headers | `hostile`: `a_forged_forwarding_header_does_nothing` and the three after it |
| Fuzzing: 13 targets, 11 minutes each, corpus kept, a short run in CI | [docs/fuzzing.md](../../../docs/fuzzing.md), `verify.sh fuzz` |
| No panic on untrusted input | The server does not compile with `unwrap`, `expect`, `panic!` or indexing outside tests (D243) |
| **C** Limits for pins without an account, the lifetime, accounts required, reports, operator tools, removals | `abuse` (17 tests); that none lets the server read a pin: `none_of_this_lets_the_server_read_a_pin` |
| **D** Migrations, safe to interrupt | `data`: `data_from_the_start_of_this_session_is_brought_up_to_date`, `a_migration_can_be_cut_short_anywhere` |
| Backup, restore, the drill | `data`: `a_restore_drill_with_everything_lost`, `…_with_the_store_left`, `a_backup_in_a_bucket`; `m7-compose.sh`. What is lost and what a client is told: [self-hosting](../../../docs/self-hosting.md#restoring) |
| fsck | `data`: `fsck_finds_damage_and_repairs_what_it_can` |
| Shutdown | `data`: `a_server_that_is_stopped_leaves_nothing_half_written`, `a_slow_client_does_not_hold_up_a_stop` |
| **E** Load tool, ceilings, scaling | `tools/kunai-tools` (`kunai-load`, `kunai-synth`), [docs/scaling.md](../../../docs/performance.md), samples in `docs/bench/one-server` |
| Cheap fixes | `repos`: `an_unpin_waits_for_its_own_blocks_alone`, `unpins_at_once_each_wait_for_their_blocks`; `git`: `a_long_history_is_read_ahead` |
| The page's memory | `tests/browser/s9-memory.cjs` |
| **F** Metrics | `operator`: `metrics_count_what_happens` |
| Logs hold no secret | `check`: `the_log_holds_no_secret_whatever_is_asked`. With the real path logged on purpose it fails |
| `kunai-server check` | `check` (4 tests), `m7-compose.sh` |
| Releases and the installer | `scripts/install-test.sh`; Linux binaries built and started here |
| Runbooks, and documents that match the code | `scripts/docs-test.sh` |
| **G** Readiness report | [docs/production-readiness.md](../../../docs/production-readiness.md); `docs-test.sh` checks that each test it names exists |

## What did not work as the instructions assumed

- **The install command cannot work for a stranger yet.** The repository is private and has no release. The README and the app name
  the real command; it works once you make the repository public, merge to the default branch and push a tag.
- **The release workflow has never run,** because that needs a tag. The Linux part ran here by hand. No Mac binary was ever built.
- **A client's peak memory cannot be read from its parent on Linux** as the test did it: the kernel counts the parent's memory at the fork (D227).
- **"Removed after a lifetime if never opened through a link"** needs the server to remember that a link was used. It keeps the minute of the last use, which it had already.
- **A report has to hold the link's token,** or the operator could not open it. It is the one place where the server keeps one, until the report is closed (D249).
- **50 million blocks were 50 million rows,** without 50 million files beneath them.
- **A longer write-ahead log is not free.** It gave an eighth more publishes and broke a disk target of session 8. The gate caught it, and it was taken back.
- **The purge of an unpin stays the slowest path under load.** The first fix, each unpin for itself, was measured and did not help a mixed load. The second shares the deletion (D258).

## Bugs found on the way

- A tree nested without end stopped the server; sums of declared sizes overflowed; numbers too large for the index were not refused.
- A signed claim could be sent again and undo what came after it.
- One sealed block could open as two texts under two keys. Readers now refuse it, with no change of format (D244). It costs up to 57% more time to open 1 MiB (1.6 to 2.5 ms).
- File names could send commands to a terminal.
- Reads waited for writes on one database connection.
- The public address answered before the operator's address was there. CI found it.
- Compose restarted kunai before Kubo (D255).
- Removing a saved link asks for a second click, and forgot that it had asked when the list was drawn again in between (`s7-panel.cjs`).
- A page could read more than six blocks at once when the list of pins was read beside it. CI found it, on a slow machine (`s8-blocks.cjs`).

## Checks that were changed, and why

- `big.rs`: how memory is measured. The limit is the same.
- The kill-point tests are ignored in release builds, by name. They run in debug, which CI and `verify.sh` also run.
- Tests and scripts that read detail from `/healthz` ask the operator's address.
- Links and addresses of a removed or denied pin answer 410 where the tests expected 404.
- `m7-compose.sh`: expects the operator's port on 127.0.0.1, restores with `restore.sh`, runs `check`, reads JSON logs.
- The client-address test in `e2e.rs` names a trusted proxy, since none is trusted by default.
- `direct.rs`: 17 requests at once are allowed, not 16: sixteen ahead of the reader and the one it waits for. `check-block-url` also tries `meta/layout`.
- `kubo_queue.rs`: the stand-in Kubo stops counting a put that kunai has given up on.
- `m0-rollback.sh` restores with `--exact`, because a plain restore now moves versions on so that clients do not see a rollback (D253).
- `bench.py`, `big_load.py`, `many-pins.sh`: they lift the limits for pins without an account. `big-load.sh` says so when `big.localhost` does not resolve, as in this container, where I added it to `/etc/hosts`.
- Browser tests (`lib.cjs`) accept a refused publish (409) if a later one was taken. Two pages that write the account's list at once
  meet like this by design, and the browser prints it as an error. `s9-left-page.cjs` makes it happen, and shows that any other 409 still fails.
- `cli.rs`: the length of a link's life may be up to 5 s short of 7 days, since the CLI reads its clock twice. It failed when a second passed in between.
- `staging.rs` compares the time that a quarter of the requests beat, not the median, with the same limit. A busy disk failed it in CI.
  With the disk kept busy it passed 15 of 15 times; with the fault it is there for put back, it failed 5 of 5 (90 ms against 5).
- Tests of the server take the operator's port from outside the range that the system gives to connections; another one had taken it.
- `install-test.sh`: tests two ways to install, and bad downloads. `stranger.sh` uses python3 in place of `sqlite3`. `s2-git.cjs` tries its cleanup again.

## Verified only offline

- No CDN, R2, public DHT, Safari, Firefox or phone. Cloudflare was a stand-in, R2 was MinIO.
- Power loss was a killed process. The alert rules were not run in a Prometheus. The runbooks for a leaked key and a compromise were written, not practised.
- All speeds are loopback speeds.

## What you need to do by hand

1. Settle GitHub's billing or spending limit, or make the repository public, where CI costs nothing. Then run the workflow once on this
   branch. If 300 minutes a push are too many, let the slow jobs run for pull requests only; I kept every push, as you asked.
2. Put an address in `SECURITY.md` in place of `[CONTACT EMAIL]`.
3. Make the repository public and push a tag, or the install command stays wrong. Watch the first release run, above all the Mac one.
4. Get the cryptography reviewed. The brief is ready; its eight questions are the ones I could not answer.
5. Ask a lawyer what your country asks of a host, before the first report comes.
6. Set the numbers in the plans file. The defaults are guesses.
7. On the first real server do steps 5 and 6 of [the deploy runbook](../../../docs/self-hosting.md): the cache rules and the client addresses.
