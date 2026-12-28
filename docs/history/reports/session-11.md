# Kunai iteration 2, session 11: a bad deploy, a lost key, a lost disk

What could be closed without a server and without a change of format. Branch `claude/nice-volta-lsbu7v`, from the default branch, which holds
session 10. Choices are D287 to D308 in [DECISIONS.md](../../../DECISIONS.md). **No record, protocol or cryptographic construction was changed.**

All five milestones are built. What is short of what was asked:

- **`require-sri-for` no longer exists in any browser.** Its successor, `Integrity-Policy`, is sent; it covers scripts. WebAssembly and the folder worker have no header that would force a hash, so the app checks theirs itself.
- **Power was never cut.** The order of writes and flushes is read out of the server's system calls. A simulated cut (a scratch file system stopped without its journal) needs a mount that this sandbox refuses.
- **The phone is an emulation:** Chromium with its processor slowed down 4 and 6 times.
- **Nothing is signed for real.** The release key is the owner's to make. Until its public half replaces the placeholder, `install.sh` installs nothing, on purpose, and `check-app` reports every instance as unsigned.

## How to check it

```bash
scripts/setup.sh
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all      # or s11, this session's gate alone
```

**Result:** `scripts/verify.sh all` passed as one run on Linux, at commit `fac4f17`: exit 0, all 27 gates, in 170 minutes on 4 cores, from an empty `target/`. 402 tests in debug and 395 in release
(the seven that need kill points are left out there), and every browser test in both themes and at phone width. It took 22 GB of disk at the most; it asks for 25. Commits after that one change documents only.

It was not the first try. Three runs before it stopped, and what they found is fixed: `verify.sh all` ended without a word where nothing had been built yet; the canary's test wanted a kill point, which a release build does not have;
and two browser tests, `s11-ways` and `s11-app`, looked at the page a moment too early. Here `cgr.dev` cannot be reached, so MinIO ran as a program built from its source (`KUNAI_MINIO_BIN`), and `big.localhost` had to be added to `/etc/hosts`;
`all` now asks for that name before it starts.

**CI does not run.** GitHub still starts no job: "recent account payments have failed or your spending limit needs to be increased". Everything here was checked by `scripts/verify.sh` on Linux and by nothing else.

## What you have to do

1. **Make the release key** and put its public half in the two places that [docs/releases.md](../../../docs/releases.md) names. No release can be installed before that.
2. **Turn on what is off:** the replica (`COMPOSE_PROFILES=replica` and a second bucket), `KUNAI_CANARY_SECS=300`, and Prometheus with `deploy/alerts.yml` and somebody it can wake.
3. **Read [docs/design-rotation.md](../../../docs/design-rotation.md)** before the outside review is ordered: the reviewer should see it with the brief.
4. Settle GitHub's billing, or make the repository public.

## Each requirement, and what shows it

| Milestone 0 | Test |
| --- | --- |
| Re-key memory is flat. It was not the re-key but glibc, which stops giving large blocks back once one was freed | `rekeying_a_larger_file_takes_no_more_memory`, on two cores: 89 MiB for a 192 MiB file, 90 for 576. Made to hold every block: 404 and 861 MiB, and it fails |
| "Disk 90% full" counts as `df` does | `space_that_can_never_be_used_is_not_taken` |
| A store that is gone is a 503 and shows in health | `a_store_that_is_gone_is_an_error_and_not_a_missing_block` |
| `verify.sh all` in one run | Above. Temporary files go after each gate; it refuses to start with too little disk and prints what it took |
| Fuzzing. No crash and no hang: an hour each for `http`, `render` and `names`, 16 minutes for each of the other eleven ([docs/fuzzing.md](../../../docs/fuzzing.md#what-was-run)). `http` and `render` still reached new code at the end of their hour | `the_corpus_runs_clean`, with 3,725 inputs more |
| kunai's own commits say so | `a_commit_kunai_adds_is_announced_and_signed_as_its_own` |

| A: a bad deploy can be seen | Test |
| --- | --- |
| A signed manifest, the build ID in the app, `kunai check-app` | `the_manifest_lists_every_file_the_app_serves`, `check_app_passes_what_was_signed_and_nothing_else` |
| A hash on every load | `every_load_carries_an_integrity_hash`, `s11-app.cjs` |
| Trusted Types, without a change of behaviour | `s11-app.cjs` |
| Signed releases, an installer that refuses others. `ssh-keygen` signatures: no service, no new tool | `scripts/install-test.sh`, `signatures_by_ssh_keygen_are_read` |
| The seed wrapped in the browser | `s11-app.cjs`. [What it does not stop](../../../docs/threat-model.md#the-seed-in-the-browsers-storage) |
| HSTS, `Permissions-Policy`, CORP, robots.txt, a limit for headers | `the_browser_is_told_what_it_may_do`, `robots_are_kept_from_pins_and_links`, `a_request_with_large_headers_is_refused` |
| The CLI's files are the owner's alone | `the_config_directory_is_its_owners_alone` |

| B: losing a key | Test |
| --- | --- |
| A phrase of 24 words, checked, in the app and the CLI | `the_vectors_of_the_standard`, `a_new_key_comes_with_a_phrase_that_brings_it_back`, `s11-ways.cjs` |
| Several passkeys. **This did not exist:** one could be made, none listed or removed | `one_seed_has_several_passkeys_and_any_can_be_taken_away`, `s11-ways.cjs` |
| The number of ways back, with a warning at one or none | `s11-ways.cjs` |
| Rotation, and a key that writes one pin | [docs/design-rotation.md](../../../docs/design-rotation.md), a design |

| C: losing the disk | Test |
| --- | --- |
| Litestream beside the server, optional, in Compose | `scripts/s11-replica-compose.sh`, `nothing_waits_for_the_replica` |
| The drill: disk destroyed under load | `a_disk_lost_under_load_costs_seconds` |
| Every durable write audited, four flushes added | `what_a_client_is_told_is_on_the_disk`, `a_restore_changes_the_index_in_one_step`; [docs/durability.md](../../../docs/durability.md) |
| A store that stalls | `a_store_that_stalls_makes_requests_fail_soon_and_not_pile_up`, `a_publish_into_a_store_that_stalls_says_so_and_can_be_sent_again`; Kubo: `writes_do_not_wait_for_kubo` |

| D: knowing it works | Test |
| --- | --- |
| The canary | `the_canary_runs_each_step_and_leaves_nothing`, `the_next_canary_takes_away_what_a_kill_left`, `a_canary_that_fails_says_which_step` |
| The index against the store, each hour | `a_sample_finds_what_the_store_lost` |
| Alert rules, in a real Prometheus | `scripts/s11-alerts.sh`: 38 tests of 17 rules, and three alerts fired for a real reason |
| Proof of work | `a_pin_without_an_account_needs_work_and_one_answer_does_for_it`, `files_folders_versions_and_pushes_go_through`, `s11-work.cjs` |

## Measurements

**The disk drill.** Pins and share links made as fast as three clients can, then the disk is destroyed and the index restored from MinIO. Three runs, the last beside four fuzzers and with two more looks by `fsck`:

| | First | Second | Third |
| --- | ---: | ---: | ---: |
| Pins made before, and as many links | 389 | 235 | 209 |
| Lost | 4 links | 2 links | 9 links |
| Oldest thing lost, before the disk went | 0.47 s | 0.36 s | 0.83 s |
| Serving again after | 6.1 s | 3.6 s | 15.3 s |

No pin was lost, since pins can be read back from the store. A lost link answers 404 as one that never was, and its maker has to make another. On a real network the delay to the bucket is added.

**Proof of work**, average time: at 18 bits 0.2 s on this machine, 0.6 s at 4x slower, 1.2 s at 6x slower; at 20 bits 0.6, 2.6 and 4.8 s. The luck of the draw spreads it: one in twenty takes three times the average. 18 is what the documents suggest.

## What was found on the way

- **With a replica attached, every unpin stood the whole server still for five seconds.** Found by the drill. SQLite waits for readers before it empties its log, and Litestream always reads. It now waits a quarter of a second once, and leaves it to the sweep.
- **Litestream does not count its errors.** With its bucket gone, its error metrics stay at 0. The alert compares what the index did with what was sent.
- **`restore.sh --replica` could not write into a new volume.** Found by running the Compose drill for the first time.
- **Two threads of one program shared a temporary file** when they saved the CLI's state, since milestone A, and one of them failed. The full test run found it (`threads_that_write_one_file_do_not_disturb_each_other`).
- A deleted block could have come back after a power cut while the index had forgotten that it was to go; and a restored index could have had the old one's log played into it.

## Verified only offline

MinIO stood in for S3 and R2, a fake for a store that hangs, Chromium's virtual authenticator for passkeys, Chromium alone for browsers, a test key for the release key.
`check-app` ran against local servers only. Litestream, Prometheus and Kubo ran in containers on one machine.

## Checks that were changed, and why

- `rekeying_a_larger_file_takes_no_more_memory`: runs on two cores whatever the machine has, and allows less: 24 MiB of growth and 124 MiB in all.
- `m5-web`, `m6-links`, `m7-repo`, `s8-blocks`: they read the clipboard from a page of their own beside the app, because the new `Permissions-Policy` lets the app write there and not read.
- `e2e.rs` and `s5-shell.cjs` allow one inline block in a page, the import map with the hashes, if it is exactly the one whose hash the policy names. Any other still fails.
- `s5-screens.cjs` copied the browser's storage from one profile to another; the seed in it is sealed now, so it is put in as a seed.
- `s10-refs.cjs` also waits for the words about kunai's own commit.
- `a_name_that_is_far_too_long_costs_nothing`: names of 15,000 characters where it had 60,000, because an address that long is now refused by its length; that is checked beside it.
- `s11-app.cjs` puts an old build's seed into the storage while no page of the app is open, and `s11-ways.cjs` waits for the phrase to be hidden: both raced with the app.
- The dev profile keeps line tables only, for disk.

## What did not work as the instructions assumed

- A policy that *requires* hashes does not exist as such any more (above).
- `install-test.sh` needs the whole history: a shallow clone has to be deepened first (`git fetch --unshallow`).
- A server killed in the middle of a publish leaves blocks that nothing names. The disk drill first took a clean `fsck` for granted; it now checks that nothing else is wrong and that `--repair` removes them.
