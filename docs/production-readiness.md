# Is kunai ready for strangers?

As of session 10. Not yet: the code is in a state to be tried in public, and nobody has done so. Every
result here was made on one machine without a public network. What is left needs a server, or a decision of the owner.

**Status.** *Fixed and tested*: a test in this repository fails without it, and is named. *Fixed, offline only*: tested, but what it
meets in the world (a CDN, R2, the DHT, a Mac) was stood in for. *Needs a server*, *needs the owner*: nothing more can be done
here. *Deferred*: known and left. `scripts/docs-test.sh` checks that each test named here exists.

**How bad**: *high* can lose data, open content, or take the instance down; *medium* hurts one person or for a while; *low* annoys.

## Security

| Gap | How bad | Status | Evidence |
| --- | --- | --- | --- |
| **The server sends the code that handles the seed.** An instance, its CDN or whoever holds its domain can take every seed used in the browser | high | Deferred: no fix inside the browser. Written down, and the CLI does not depend on it | [threat-model.md](threat-model.md) |
| **A seed cannot be changed.** A leaked one is lost with all its pins | high | Deferred (not to be started) | [runbook-compromise.md](runbook-compromise.md), step 8 |
| No outside review of the cryptography | high | Needs the owner | The brief is ready: [crypto-review-brief.md](crypto-review-brief.md), with 9 questions we could not answer |
| Anyone could name their own address in a header and so escape limits | high | Fixed and tested | `a_forged_forwarding_header_does_nothing`, `a_header_is_believed_from_a_trusted_proxy_only` |
| Behind a proxy with nothing set, all clients share one set of limits | medium | Fixed and tested: `check` says so, and the log once | `every_mistake_is_named`, `proxy_settings_that_cannot_work_stop_the_start` |
| Cloudflare's address ranges are in the code and may change | medium | Needs the owner: compare at each upgrade | `guard.rs`, `CLOUDFLARE` |
| Slow or many senders could hold memory and connections | high | Fixed and tested | `unfinished_bodies_share_a_bounded_memory`, `one_address_cannot_take_every_connection`, `a_reader_that_stops_is_let_go` |
| A flood from many addresses | high | Needs a server: only a CDN helps | [threat-model.md](threat-model.md#a-stranger) |
| Records made to break the parser: nesting without end, sums that overflow | high | Fixed and tested | `a_tree_nested_without_end_does_not_stop_the_server`, `numbers_the_index_cannot_hold_are_refused`, 14 fuzz targets: `the_corpus_runs_clean` |
| Fuzzing was eleven minutes for each target, and 30 seconds since the formats of session 10 | medium | Deferred: two targets were still finding new paths, and the target for sealed names has had no long run | [fuzzing.md](fuzzing.md#what-was-run) |
| A signed command could be used twice | medium | Fixed and tested | `a_claim_sent_again_does_not_undo_what_came_after`, `a_command_for_another_time_place_or_purpose_is_refused` |
| The same block could be opened as two texts under two keys | medium | Fixed and tested, for sealed blocks. Metadata and grants do not commit to their key | `a_block_with_another_nonce_is_refused`; the brief, question 3 |
| Names in a pin could send commands to a terminal | medium | Fixed and tested | `names_do_not_reach_the_terminal_as_commands` |
| Logs could hold an address, a token or a path | high | Fixed and tested, for kunai's log. A proxy has its own | `the_log_holds_no_secret_whatever_is_asked`; [the proxy's log](self-hosting.md#share-links-and-the-proxys-log) |
| Keys stay in memory where the compiler copied them, and in JavaScript | low | Deferred: not possible to wipe | [threat-model.md](threat-model.md#limits-that-hold-for-everyone) |
| `chrono` is unmaintained (RUSTSEC-2026-0543) | low | Deferred to 2027-03-31: only reads times from the S3 store | [dependencies.md](dependencies.md#today) |
| Nobody can report a hole: `SECURITY.md` has a placeholder | medium | Needs the owner | [SECURITY.md](../SECURITY.md) |

## Abuse

| Gap | How bad | Status | Evidence |
| --- | --- | --- | --- |
| Anyone could fill the disk with new keys | high | Fixed and tested | `an_address_gets_so_many_new_pins_a_day_without_an_account`, `an_address_gets_so_many_bytes_a_day_without_an_account`, `pins_without_an_account_share_one_total` |
| **Whoever has many addresses uses up the total for pins without an account**, and then no stranger can publish | medium | Deferred: that is what the total is for. `KUNAI_PLANS` can ask for accounts | `an_instance_can_ask_for_an_account` |
| Unclaimed pins stayed for ever | medium | Fixed and tested | `a_pin_that_nobody_opens_and_nobody_keeps_goes_when_its_time_is_up`, `the_cli_says_when_a_pin_goes_and_how_to_keep_it` |
| Accounts are free too: a key is an account | medium | Fixed and tested, as far as it goes: so many a day for an address, or only accounts the operator named | `an_address_starts_so_many_accounts_a_day`, `an_instance_can_take_only_accounts_it_knows` |
| No way to report a link | high | Fixed and tested | `anyone_can_report_a_link_and_the_operator_can_open_it`, `reports_have_a_limit` |
| Removal left no trace, and looked like a pin that never was | medium | Fixed and tested | `a_removed_pin_says_that_the_instance_removed_it`, `the_log_of_removals_only_grows` |
| **The operator cannot find bad content nobody reports**, or other pins of someone who claimed none | high | Deferred by design: the server reads nothing | `none_of_this_lets_the_server_read_a_pin` |
| What the law asks of a host in your country: terms, a contact, notice periods, evidence, child abuse material | high | Needs the owner, and a lawyer | [runbook-report.md](runbook-report.md) |
| The default limits are guesses | medium | Needs a server: watch `kunai_limit_hits_total` | [plans.md](plans.md) |

## Data

| Gap | How bad | Status | Evidence |
| --- | --- | --- | --- |
| Data of an older version was refused | high | Fixed and tested, from the layout at the start of this session | `data_from_the_start_of_this_session_is_brought_up_to_date`, `a_migration_can_be_cut_short_anywhere` |
| Going back a version needs a backup | medium | Deferred: there are no migrations back | [runbook-upgrade.md](runbook-upgrade.md) |
| No backup of index and blocks together | high | Fixed and tested, with a local store and MinIO | `a_restore_drill_with_everything_lost`, `a_restore_drill_with_the_store_left`, `a_backup_in_a_bucket`; `scripts/m7-compose.sh` |
| **All since the last backup is lost with the disk**, and what was removed since comes back | high | Deferred: said to client and operator. A replica of the database (Litestream) would make it seconds | [the table](self-hosting.md#restoring) |
| A stop could leave a write half done | high | Fixed and tested | `a_server_that_is_stopped_leaves_nothing_half_written`, `a_client_that_hangs_up_cuts_nothing_in_half` |
| Nobody could tell whether index and store agree | medium | Fixed and tested | `fsck_finds_damage_and_repairs_what_it_can` |
| A power cut was only simulated by killing the process | medium | Needs a server | `tests/data.rs` kills it at every step; `fsync` was not tested by cutting power |
| R2 was never used, only MinIO | medium | Needs a server | Gate `s8` with MinIO |
| Removed content stays in backups for `--keep` nights, and on IPFS nodes that fetched it for good | medium | Deferred: documented | `a_backup_forgets_what_it_should`; [runbook-removal.md](runbook-removal.md) |
| If the local store's directory is missing, blocks answer 404, not an error | low | Deferred: `kunai_up` says 0 | `metrics_count_what_happens` |

## Load

| Gap | How bad | Status | Evidence |
| --- | --- | --- | --- |
| **One writer**: about 780 publishes a second here | medium | Deferred: group commit is next | [scaling.md](scaling.md) |
| Readers waited for writers | medium | Fixed, measured | [bench/one-server](bench/one-server): links at 16 clients from 2,558 to 5,428 a second |
| A small unpin waited for everybody's removals | medium | Fixed and tested | `an_unpin_waits_for_its_own_blocks_alone`, `unpins_at_once_each_wait_for_their_blocks` |
| **An unpin is still slow on a saturated server**: half take over 0.9 s with 256 clients at once | low | Deferred: it answers only when the blocks are gone, and waits for the one writer | [scaling.md](scaling.md) |
| Kubo falls behind a long burst | medium | Deferred: it catches up at 300 versions a second | [scaling.md](scaling.md) |
| **Nobody knows how long IPNS puts take on the public network.** If 30 s, 92,000 pins are the limit | high | Needs a server | `scripts/ipns-measure.sh` |
| Long histories cloned slowly over a real distance | medium | Fixed and tested | `a_long_history_is_read_ahead` |
| The app's page takes 120 MB | low | 7 MB less on the pages that seal nothing; the rest is Chromium | `tests/browser/s9-memory.cjs` |
| All speeds are loopback speeds of a shared machine | medium | Needs a server | [scaling.md](scaling.md) |

## Operations

| Gap | How bad | Status | Evidence |
| --- | --- | --- | --- |
| A failed purge was forgotten | high | Fixed, offline only: a stand-in for Cloudflare | `a_failed_purge_is_kept_and_sent_later`, `a_refused_url_does_not_hold_up_the_rest` |
| **Cloudflare's rules (cache, purge, `/s/`) were never tried on Cloudflare** | high | Needs a server | [the CDN rule](self-hosting.md#the-cdn-rule); [runbook-deploy.md](runbook-deploy.md), step 5 |
| Health told strangers everything | low | Fixed and tested | `healthz_tells_the_public_two_things`, `the_operators_address_is_not_read_by_a_web_page` |
| No metrics | medium | Fixed and tested. The alert rules were not run in a Prometheus | `metrics_count_what_happens` |
| A wrong setting showed only when it hurt | medium | Fixed and tested | `every_mistake_is_named`, `a_wrong_setting_stops_the_start` |
| No binaries | medium | Fixed, offline only: Linux builds were made and started here (arm64 under qemu), macOS never | `scripts/install-test.sh`, `scripts/release-build.sh`, `.github/workflows/release.yml` |
| **The install command does not work for a stranger:** the repository is private, and there is no release | high | Needs the owner: make it public, merge, push a tag | GitHub says `private: true`, 0 releases |
| **CI does not run now:** GitHub refuses to start jobs until the account's payment or spending limit is settled. A full run takes about 300 minutes of a private repository's allowance; a public one pays nothing | high | Needs the owner | `.github/workflows/ci.yml`; the message on the runs of 2026-12-24 |
| Releases are not signed; the Mac ones are not notarised | medium | Needs the owner: somebody has to keep a key | D263 |
| The CLI was silent while it waited | low | Fixed and tested | `a_wait_is_announced_with_its_length`, `waiting_ends_with_a_clear_error` |
| Runbooks nobody has followed in earnest | medium | Needs a server: deploy, upgrade and restore were run by scripts, the rest was only written | `scripts/m7-compose.sh` |
| One operator, no second pair of eyes, nobody on call | high | Needs the owner | |

## The app

| Gap | How bad | Status | Evidence |
| --- | --- | --- | --- |
| Only Chromium, no Safari, no Firefox, no phone; passkeys only with a virtual authenticator | high | Needs a server and devices | Gate `s5`, `m4` |
| Not tried with a screen reader | medium | Needs the owner | Names, roles, focus and contrast are tested by gate `s5` |
| An IPFS node of a stranger fetched a pin on a closed network only | medium | Needs a server | `scripts/stranger.sh`, `scripts/exit-test.sh` (never run) |
| A cancelled folder upload in the browser starts over | low | Deferred | |
| Commit messages and file names are not scanned for secrets | low | Deferred | |

## What was not to be started, and what was learned about it

- **Deployment.** One command, and `check` before it. The first hour should go to steps 5 and 6 of
  [runbook-deploy.md](runbook-deploy.md): the cache rules and the client addresses are what cannot be tested here.
- **Seed recovery, rotation or delegation.** The threat model and two runbooks end at this. A pin's ID is a key made from the seed,
  so a new seed is a new ID: rotation needs a signed statement that one ID follows another, in a new record. It is the first
  format change worth making, and the reviewer's question 8.
- **Packing small blocks.** The index carries 50 million blocks without trouble, so it is not needed for that. It would help S3's price
  per request, and it makes removal and `fsck` harder.
- **Compression.** Nothing new. It must come before sealing, and sizes would then say more about the text than they do.
- **Uploads straight to the store.** Uploading was limited by the server's memory and is bounded; it was not what gave out. It would
  move the check of each hash to the store, which also has to refuse a block over its size.
- **A second server.** The writer, not the machine, is the limit, so it would not help. Limits, locks and counts live in memory
  ([scaling.md](scaling.md)).
- **Publishing a key openly.** Then the operator could be told what is in a pin, and would have to act on it. Lifetimes, reports and
  the CDN's cache were all built on the server not knowing.
- **Public profiles.** `owned` works because an account is private to the operator. A public one ties a person's pins together for everybody.

## The ten things most likely to hurt in the first month

1. **The cache in front is set wrong**: a removed pin goes on being served, or a link's answer is kept. Nothing here can see it. Do step 5 of the deploy runbook, again after each change at the CDN.
2. **Somebody publishes something terrible and nobody tells you**, or somebody tells you and you have no lawyer's answer. The server cannot look.
3. **Someone loses their key**, or gives it away, and learns that there is no way back. This will be most of the mail.
4. **All clients share one address** because the proxy is not named in `KUNAI_TRUSTED_PROXIES`, and the first busy day everybody gets 429.
5. **The disk fills**, by one person or by growth, and new pins are refused at 90%. Alert at 80%.
6. **IPNS records run out** because puts on the DHT take longer than anyone measured. Pins still open here, and stop resolving on IPFS.
7. **The backup was never restored**, or stopped weeks ago. Then the disk goes.
8. **Safari or a phone does something Chromium does not**: a passkey, the clipboard, storage that the browser clears after 7 days, and a seed with it.
9. **A change at the instance reaches seeds**: a dependency, a leaked token of the repository, a mistake in the page. One account's security protects everybody who uses the app.
10. **Someone with many addresses uses up the room for pins without an account**, and publishing stops for strangers until you ask for accounts.
