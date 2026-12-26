# Is kunai ready for strangers?

As of session 12. Not yet: the code is in a state to be tried in public, and nobody has done so. Every
result here was made on one machine without a public network. What is left needs a server, or a decision of the owner.

**Status.** *Fixed and tested*: a test in this repository fails without it, and is named. *Fixed, offline only*: tested, but what it
meets in the world (a CDN, R2, the DHT, a Mac) was stood in for. *Needs a server*, *needs the owner*: nothing more can be done
here. *Deferred*: known and left. `scripts/docs-test.sh` checks that each test named here exists.

**How bad**: *high* can lose data, open content, or take the instance down; *medium* hurts one person or for a while; *low* annoys.

## Security

| Gap | How bad | Status | Evidence |
| --- | --- | --- | --- |
| **The server sends the code that handles the seed.** An instance, its CDN or whoever holds its domain can take every seed used in the browser | high | Deferred: no fix inside the browser. It can now be *seen* from outside: `kunai check-app` compares what is served with a signed release. Not that one visitor is sent something else | `check_app_passes_what_was_signed_and_nothing_else`; [threat-model.md](threat-model.md) |
| One changed script or WebAssembly file (a CDN, a cache) would run | medium | Fixed and tested: every load has its hash. Only the page itself could change them | `every_load_carries_an_integrity_hash`, `tests/browser/s11-app.cjs` |
| The seed lay as plain bytes in the browser's storage | medium | Fixed, tested in Chromium: sealed under a key the browser does not hand out. No help against script in the page, nor for a copy of the whole profile | `tests/browser/s11-app.cjs`; [threat-model.md](threat-model.md#the-seed-in-the-browsers-storage) |
| No HSTS, no `Permissions-Policy`, no robots.txt, headers without a limit | medium | Fixed and tested | `the_browser_is_told_what_it_may_do`, `robots_are_kept_from_pins_and_links`, `a_request_with_large_headers_is_refused` |
| The CLI's directory and files could be read by others on the machine | medium | Fixed and tested, for what is there too | `the_config_directory_is_its_owners_alone` |
| **A seed cannot be changed.** A leaked one is lost with all its pins | high | Deferred: designed, not built. It needs a new record and the outside review | [design-rotation.md](design-rotation.md); [runbook-compromise.md](runbook-compromise.md), step 8 |
| An agent that is to write one pin holds the key to all of them | high | Deferred: designed, not built | [design-rotation.md](design-rotation.md) |
| **A lost seed was the end**, and nothing warned of it | high | Fixed and tested: a recovery phrase at the first pin and `kunai key new`, several passkeys, and the account says how many ways lead back. Who ignores it still loses everything | `a_new_key_comes_with_a_phrase_that_brings_it_back`, `one_seed_has_several_passkeys_and_any_can_be_taken_away`, `tests/browser/s11-ways.cjs` |
| No outside review of the cryptography | high | Needs the owner | The brief is ready: [crypto-review-brief.md](crypto-review-brief.md), with 9 questions we could not answer |
| Anyone could name their own address in a header and so escape limits | high | Fixed and tested | `a_forged_forwarding_header_does_nothing`, `a_header_is_believed_from_a_trusted_proxy_only` |
| Behind a proxy with nothing set, all clients share one set of limits | medium | Fixed and tested: `check` says so, and the log once | `every_mistake_is_named`, `proxy_settings_that_cannot_work_stop_the_start` |
| Cloudflare's address ranges are in the code and may change | medium | Needs the owner: compare at each upgrade | `guard.rs`, `CLOUDFLARE` |
| Slow or many senders could hold memory and connections | high | Fixed and tested | `unfinished_bodies_share_a_bounded_memory`, `one_address_cannot_take_every_connection`, `a_reader_that_stops_is_let_go` |
| A flood from many addresses | high | Needs a server: only a CDN helps against requests. Against *publishing* an operator can ask for proof of work (off by default) | `a_pin_without_an_account_needs_work_and_one_answer_does_for_it`; [what it costs](self-hosting.md#a-flood-from-many-addresses) |
| Records made to break the parser: nesting without end, sums that overflow | high | Fixed and tested | `a_tree_nested_without_end_does_not_stop_the_server`, `numbers_the_index_cannot_hold_are_refused`, 14 fuzz targets: `the_corpus_runs_clean` |
| Fuzzing since the formats of session 10 was 30 seconds for each target | medium | Fixed: 16 minutes each, and three hours each for `http` and `render`. Nothing found; both still reached new code at the end | [fuzzing.md](fuzzing.md#what-was-run) |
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
| **Whoever has many addresses uses up the total for pins without an account**, and then no stranger can publish | medium | Fixed, as far as it goes: `KUNAI_WORK_BITS` makes each pin cost a second of a phone, or much less of a rented machine; `KUNAI_PLANS` can ask for accounts | `a_pin_without_an_account_needs_work_and_one_answer_does_for_it`, `an_instance_can_ask_for_an_account` |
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
| All since the last backup was lost with the disk | high | Fixed and tested, with MinIO: Litestream copies the index each second; optional. In the drill under a second was lost: links of that time, no pin. **Without it, or if the bucket goes too, it is still a day** | `a_disk_lost_under_load_costs_seconds`, `scripts/s11-replica-compose.sh`; [how](self-hosting.md#losing-the-disk-loses-seconds) |
| A stop could leave a write half done | high | Fixed and tested | `a_server_that_is_stopped_leaves_nothing_half_written`, `a_client_that_hangs_up_cuts_nothing_in_half` |
| Nobody could tell whether index and store agree | medium | Fixed and tested | `fsck_finds_damage_and_repairs_what_it_can` |
| A power cut was only simulated by killing the process | medium | Every durable write was audited, four missing flushes fixed, and their order is tested. Needs a server: power was never cut | `what_a_client_is_told_is_on_the_disk`, `a_restore_changes_the_index_in_one_step`; [durability.md](durability.md) |
| A block store that hangs held every request for minutes | high | Fixed and tested | `a_store_that_stalls_makes_requests_fail_soon_and_not_pile_up` |
| Nobody would notice a lost block until it was read | medium | Fixed and tested: a sample each hour, with a metric | `a_sample_finds_what_the_store_lost` |
| R2 was never used, only MinIO | medium | Needs a server | Gate `s8` with MinIO |
| Removed content stays in backups for `--keep` nights, and on IPFS nodes that fetched it for good | medium | Deferred: documented | `a_backup_forgets_what_it_should`; [runbook-removal.md](runbook-removal.md) |
| If the local store's directory is missing, blocks answered 404 | low | Fixed and tested: 503, and `/healthz` says it | `a_store_that_is_gone_is_an_error_and_not_a_missing_block` |
| New pins were refused with space left, where a disk has space the server may not use | medium | Fixed and tested | `space_that_can_never_be_used_is_not_taken` |

## Load

| Gap | How bad | Status | Evidence |
| --- | --- | --- | --- |
| **One writer** | medium | Better, and tested: publishes that arrive together are one transaction. Short of what was aimed at: a publish still waits for four flushes in a row | `each_job_stands_and_falls_alone`, `nobody_is_told_of_what_was_lost`; [scaling.md](scaling.md) |
| Readers waited for writers | medium | Fixed, measured | [bench/one-server](bench/one-server): links at 16 clients from 2,558 to 5,428 a second |
| A small unpin waited for everybody's removals | medium | Fixed and tested | `an_unpin_waits_for_its_own_blocks_alone`, `unpins_at_once_each_wait_for_their_blocks` |
| An unpin was slow on a saturated server: half took over 1.7 s with 256 clients at once | low | Better: about a third of that. It answers only when the blocks are gone | [scaling.md](scaling.md) |
| Kubo falls behind a long burst | medium | Deferred: it catches up at 300 versions a second | [scaling.md](scaling.md) |
| **Nobody knows how long IPNS puts take on the public network.** If 30 s, 92,000 pins are the limit | high | Needs a server | `scripts/ipns-measure.sh` |
| Long histories cloned slowly over a real distance | medium | Fixed and tested | `a_long_history_is_read_ahead`, `a_large_fetch_that_breaks_off_leaves_nothing_half_done` |
| A first publish into an object store made one object for each small file | medium | Fixed and tested, with MinIO: small blocks share objects (`KUNAI_PACKS`). R2 was never used | `small_blocks_share_an_object_and_nobody_can_tell`, `a_kill_at_any_step_loses_nothing` |
| A history took 16 times git's space | medium | Better: about 6 times, by compression. Differences between versions are not stored | [performance.md](performance.md#session-12-smaller-and-farther-away) |
| The app's page takes 120 MB | low | 7 MB less on the pages that seal nothing; the rest is Chromium | `tests/browser/s9-memory.cjs` |
| All speeds were loopback speeds of a shared machine | medium | Better: measured with 20 and 80 ms of delay put in. Loss, small bandwidth and a second machine still need a server | [performance.md](performance.md#session-12-smaller-and-farther-away) |

## Operations

| Gap | How bad | Status | Evidence |
| --- | --- | --- | --- |
| A failed purge was forgotten | high | Fixed, offline only: a stand-in for Cloudflare | `a_failed_purge_is_kept_and_sent_later`, `a_refused_url_does_not_hold_up_the_rest` |
| **Cloudflare's rules (cache, purge, `/s/`) were never tried on Cloudflare** | high | Needs a server | [the CDN rule](self-hosting.md#the-cdn-rule); [runbook-deploy.md](runbook-deploy.md), step 5 |
| Health told strangers everything | low | Fixed and tested | `healthz_tells_the_public_two_things`, `the_operators_address_is_not_read_by_a_web_page` |
| No metrics | medium | Fixed and tested. The alert rules run in a real Prometheus, and each has a test of when it fires | `metrics_count_what_happens`, `scripts/s11-alerts.sh` |
| Nothing said whether publishing and reading *work* | high | Fixed and tested: a canary inside the server, off by default. DNS, TLS and the proxy need a monitor outside | `the_canary_runs_each_step_and_leaves_nothing`, `a_canary_that_fails_says_which_step` |
| Nobody is told when an alert fires | high | Needs the owner: an Alertmanager, and someone who reads it | [alerts](self-hosting.md#alerts) |
| A wrong setting showed only when it hurt | medium | Fixed and tested | `every_mistake_is_named`, `a_wrong_setting_stops_the_start` |
| No binaries | medium | Fixed, offline only: Linux builds were made and started here (arm64 under qemu), macOS never | `scripts/install-test.sh`, `scripts/release-build.sh`, `.github/workflows/release.yml` |
| **The install command does not work for a stranger:** the repository is private, and there is no release | high | Needs the owner: make it public, merge, push a tag | GitHub says `private: true`, 0 releases |
| **CI does not run now:** GitHub refuses to start jobs until the account's payment or spending limit is settled. A full run takes about 300 minutes of a private repository's allowance; a public one pays nothing | high | Needs the owner | `.github/workflows/ci.yml`; the message on the runs of 2026-12-24 |
| Releases are not signed; the Mac ones are not notarised | medium | Signing and checking are built and tested with a test key. Needs the owner: make the key and put its public half in the place of the placeholder; until then the installer installs nothing | [releases.md](releases.md), `scripts/install-test.sh` |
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
| The app cannot turn compression off for a pin; the CLI can, and the app keeps to what is set | low | Deferred | D324 |

## What was not to be started, and what was learned about it

- **Deployment.** One command, and `check` before it. The first hour should go to steps 5 and 6 of
  [runbook-deploy.md](runbook-deploy.md): the cache rules and the client addresses are what cannot be tested here.
- **Rotation and delegation.** The design is in [design-rotation.md](design-rotation.md). A pin's ID is a key made from the seed,
  so a new seed is a new ID: rotation needs a signed statement that one ID follows another, in a new record. It is the first
  format change worth making, and the reviewer's question 8.
- **Packing small blocks, and compression.** Both were built in session 12 (`KUNAI_PACKS`, layout 4). What compression tells by its size is in the
  [threat model](threat-model.md#compression); packs need [rule 5](self-hosting.md#the-cdn-rule) at the CDN before they are turned on beside one.
- **Storing differences between versions.** Not started. A difference needs the version it starts from, so a removed version would live on in the
  next, a link to one version would have to open another, and an unchanged file could no longer be told by its hash.
- **Uploads straight to the store.** Uploading was limited by the server's memory and is bounded; it was not what gave out. It would
  move the check of each hash to the store, which also has to refuse a block over its size.
- **A second server.** The writer was the limit, and it is less of one now: a publish mostly waits for four flushes of the disk. A second server
  would wait for the same ones. Limits, locks and counts live in memory ([scaling.md](scaling.md)).
- **Publishing a key openly.** Then the operator could be told what is in a pin, and would have to act on it. Lifetimes, reports and
  the CDN's cache were all built on the server not knowing.
- **Public profiles.** `owned` works because an account is private to the operator. A public one ties a person's pins together for everybody.

## The ten things most likely to hurt in the first month

1. **The cache in front is set wrong**: a removed pin goes on being served, or a link's answer is kept. Nothing here can see it. Do step 5 of the deploy runbook, again after each change at the CDN.
2. **Somebody publishes something terrible and nobody tells you**, or somebody tells you and you have no lawyer's answer. The server cannot look.
3. **Someone loses their key**, or gives it away, and learns that there is no way back. The app now offers a phrase and warns; many will click past it.
4. **All clients share one address** because the proxy is not named in `KUNAI_TRUSTED_PROXIES`, and the first busy day everybody gets 429.
5. **The disk fills**, by one person or by growth, and new pins are refused at 90%. Alert at 80%.
6. **IPNS records run out** because puts on the DHT take longer than anyone measured. Pins still open here, and stop resolving on IPFS.
7. **The backup was never restored**, or stopped weeks ago, and nobody turned the replica on. Then the disk goes.
8. **Safari or a phone does something Chromium does not**: a passkey, the clipboard, storage that the browser clears after 7 days, and a seed with it.
9. **A change at the instance reaches seeds**: a dependency, a leaked token of the repository, a mistake in the page. One account's security protects everybody who uses the app.
10. **Someone with many addresses uses up the room for pins without an account**, and publishing stops for strangers until you ask for accounts.
