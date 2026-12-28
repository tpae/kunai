# Kunai iteration 2, session 7: the account pin

Every seed now has one account pin: an ordinary, encrypted folder pin at a
reserved number, which any device finds from the seed alone. It holds the list of
the person's pins, their favorites, links they saved, and a profile. Before
that, a path can be re-keyed, so that whoever kept its old key is locked out of what comes next.
Milestones 0 and A to E are built. Protocol 2 did not change; the passkey's keychain
is schema 3 and schema 2 is refused by name. Choices are D172 to D192 in
[DECISIONS.md](../../../DECISIONS.md); [SPEC.md](../../../SPEC.md) has the design under "Re-keying a path"
and "The account pin".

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

`scripts/verify.sh s7` runs only this session's gate. The test that kills the
server at set points (`a_kill_at_any_step_of_a_rekey_leaves_a_pin_whole`) needs a
debug build, which is what the gate uses.

**Result:** `verify all: passed`, on commit `470c41f`, the last one with code (28 minutes,
455 checks, none skipped). An earlier run of the same code was cut off at 381 checks, none failed, when the
container restarted; this one ran from the start.

## Each requirement, and what shows it

`core` and `cli` are `cargo test -p kunai-core|kunai-cli --test account`, `repo`,
`links` and `git` the test files of that name. Browser tests are run as
`scripts/browser-test.sh tests/browser/<name>.cjs`.

| Requirement | Shown by |
| --- | --- |
| A key taken before a re-key fails after it and opens what came before | `repo`: `a_rekey_locks_out_keys_taken_before_it`; `links`: `a_rekey_ends_links_and_kept_keys_from_the_next_version_on`; `s7-rekey` |
| Siblings keep their blocks | the same three |
| A kill at each step of a re-key | `links`: `a_kill_at_any_step_of_a_rekey_leaves_a_pin_whole` |
| Links to the path end; the CLI and the app say what stays readable | `cli.rs`: `a_rekey_says_what_it_does_and_does_not`; `s7-rekey` |
| A later push does not bring the old key back | `git`: `a_push_after_a_rekey_does_not_bring_an_old_key_back` |
| The account pin is found with no lookup and no scan | `core`: `it_is_found_from_the_seed_alone_and_is_nobodys_account_key` |
| Only `profile/` can be shared, and its link reaches nothing else | `core`: `only_the_profile_can_be_shared`; `s7-account` |
| Name, bio, picture of at most 256 kB, form and display | `core`: `a_profile_has_a_name_a_bio_and_a_small_picture`; `s7-account` |
| No seed, signing key or passkey secret in it | `core`: `no_secret_is_in_it` opens every file and searches for the seed and the keys made from it |
| Keychain and account pin cannot disagree on the count | the keychain has no count; `m4-passkey`, `e2e`: `keychain_endpoints` |
| Adding or changing one pin rewrites one small file | `core`: `one_change_to_ten_thousand_pins_is_small` |
| Publish first; the list follows, is retried, never delays the pin | `cli`: `a_pin_does_not_wait_for_the_list`; `s7-account` |
| Every command and page keeps it in step | `cli`: `the_list_follows_every_command`; `git`: `a_push_of_several_commits_is_one_batch` |
| Two devices at once; a removed pin stays removed | `core`: `two_devices_writing_at_once_lose_nothing`; `cli`: `two_machines_at_once`; `s7-account` |
| A missing or broken list is rebuilt, and said so | `core`: `a_broken_index_is_rebuilt_and_a_newer_one_is_not`; `cli`: `a_missing_list_is_found_again`; `s7-account` |
| Not counted against the plan, within a cap | clients leave it out of the figure; at most 4 MiB a version, 4 versions kept. See "did not work as assumed" |
| To the server it is a pin like any other | `s7-account`, last check |
| A star is one small write; favorites load first | `s7-panel` (2.5 kB); `core`: `favorites_carry_what_a_list_shows_and_follow_the_pin` |
| A saved link is in no request but its own, and shows when it ended | `s7-panel`; `core`: `saved_links_keep_a_name_an_end_and_no_link_once_removed` |
| The list is read as it is scrolled and drawn where it is in view | `s7-panel`: 700 pins, 4 of 12 files at first, under 60 rows |
| Search sends nothing | `s7-panel` counts requests while typing |
| Both themes, phone width, other hosts, console, tokens and keys | `s5-screens`: 44 screens in each theme |

## Ten thousand pins

`scripts/many-pins.sh` publishes 10,000 real pins with one seed and measures. It fails when a
target is missed. "Spread" is after 200 old pins changed, the worse case.
All of it is [in docs/performance.md](../../../docs/performance.md#many-pins).

| | In order | Spread | Target | |
| --- | ---: | ---: | ---: | --- |
| Sign-in to a usable panel, fetching the account pin included | 284 ms | 536 ms | 1,000 ms | met |
| Uploaded when one pin is added, browser | 28.5 kB | 27.8 kB | 100 kB | met |
| The same, CLI | 30.7 kB | 31.4 kB | 100 kB | met |
| Downloaded to open the panel | 60 kB | 205 kB | | |
| One search | 3.2 ms | 3.8 ms | | |
| Reading the whole list, once, when search is opened | 477 ms | 371 ms | | |
| Memory of the page's process, all pins read | 167 MB | 166 MB | | 121 MB without pins |
| `kunai pins` | 178 ms | 175 ms | | |

All targets are met, on localhost. Over a real network the 35 to 70 small requests of
the first panel will take longer; that was not measured.

## Screens with no artboard

Built in the style of the canvas, in both themes: `AppFavorites` and `MFavorites` (favorites,
saved links and stars in the panel and on `/pins`), `AppSaveLink` and `MSaveLink` (naming a saved
link), `AppSavedOff` (a saved link that ended), `AppProfile`, `MProfile`, `AppProfileEdit` and
`MProfileEdit`, and `AppRekey` (the question before locking out). The line shown
while a list is rebuilt has no picture; `s7-account` checks it. `AppOpen`, `AppCode`, `MPins` and the
others now have stars that the canvas does not.

## What did not work as the instructions assumed

- **"Does not count against the plan" and "looks like any other pin" pull apart.** The server cannot
  leave out what it cannot recognise. The account pin is linked to no account, so it is in no account's
  total, and the clients leave it out of what they show. The cap is kept by the
  clients; a changed client could go past it, up to what the server allows any unlinked pin.
- **Nothing stored links it to the other pins, but timing can.** A pin and then the account pin are
  written from one address within seconds. An operator who logs addresses can guess. SPEC.md says so.
- **A history grows for ever.** Removed versions leave a signed record. After 4,000 writes the
  client moves to a fresh account pin, and share links to the profile end then.
- **One change is now several writes.** The default limit for one address went from 30 to 60 a minute.
  The limit per pin did not change: after about six quick changes the list falls behind, and catches
  up with the next command or page. The CLI says so.
- **Rebuilding can show the instance every pin of a seed in one run,** as finding them always did.
- **A re-key cannot take back what was read.** Old versions stay readable with the old key.

## Tests changed, and tests not seen failing

- `m5-web` counted publishes exactly while the server said "slow down". The account pin publishes too, so it now
  accepts one or more. `git`'s count of publishes includes the list's own.
- The CLI and browser tests of the account pin, the list and the panel were seen failing before their code.
  The `core` tests in `account.rs` were not: they were written with the code, and checked by breaking
  it on purpose. `a_queue_goes_on_past_what_does_not_fit` and `no_secret_is_in_it` were
  written after the code and passed at once; the second plants a seed and checks that it is found.
- `cargo clippy -D warnings` fails on lints that were there before; it is no gate.

## Bugs found on the way

- Any error page below a saved link would have marked it as ended. Only "turned off" does now.
- The panel never finished loading in a browser without an account pin, and two readers of the list
  each fetched the same amount again. Both were in this session's code.
- A pin removed by a CLI that could not write the list stayed listed. Opening it now takes it off.
- `kunai update` of a folder dropped its title when none was given.
- The first commit of this session had a test in `git.rs` that failed in parallel runs; the next fixed it.
- The WebAssembly modules carried their function names: 2.9 MB is now 1.5 MB.

## Stubbed or incomplete

- The CLI lists favorites (`kunai pins --favorites`) and cannot star a pin, save a link or edit the profile.
- The CLI keeps no blocks: each `kunai pins` fetches the whole list, 1.3 MB at 10,000 pins.
- 500 favorites and 500 saved links at most.
- Unstarred pins and forgotten links stay as empty entries until their file is full.

## Verified only offline

- Everything ran on one machine: Chromium, server and Kubo in `--offline` mode. No public gateway or peer.
- Passkeys with Chromium's virtual authenticator. No other browser was tried.
- Phone layouts at phone width in Chromium, not on a phone.

## What this says about the things not started

- **Public profile pages.** `profile/` can be shared today by a link that never ends, and shows as a folder. A
  page needs a renderer for it, and a link that survives a new generation of the account pin.
- **Likes and follows.** Following someone is a saved link to their profile. A like that others can count
  has to be public and signed, which would tie a key to pins; the account pin must not be that key.
- **GitHub sign-in.** The seed is all that matters, and a sign-in cannot give it. It could only be a claim
  in the profile, or a place for the sealed keychain.
- **Publishing a key openly.** It cannot be taken back, but re-keying now limits it to versions so far.
- **View counting.** Saved links are not probed, so opening the panel would not count as views.
- **Branches, merges, tags in the git bridge.** The list has one row and one version count for a pin.
  Several heads need a new row field and a new schema number for its files.
- **Serving blocks from R2.** The panel reads many small immutable blocks; that is where a cache near the
  reader would help most. It would also see which blocks are fetched together.

## What you need to do by hand

- Sign in again with a key file if a passkey was set up before this session: its keychain is refused.
- If you set `KUNAI_RATE_IP_BURST` or `KUNAI_RATE_IP_PER_MIN` yourself, raise them to 60.
