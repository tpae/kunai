# Kunai iteration 2, session 6: one kind of pin, one kind of link

Every pin is encrypted with keys derived from its owner's seed, every directory
and file has a key of its own, and the only way to give a pin to someone else
is a share link its owner makes. This is protocol 2: every record has schema 2,
and data of protocol 1 is refused by name. Milestones A to D are built. Choices are D143 to
D171 in [DECISIONS.md](../../../DECISIONS.md); [SPEC.md](../../../SPEC.md) describes the protocol
as it stands. New screens are in [docs/screens](../../../docs/screens).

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

`scripts/verify.sh s6` runs only this session's gate.

**Result:** `verify all: passed`, on commit `edbbc08`, the last one with code (27 minutes, 407 checks,
none skipped). It was the second full run. In the first, one browser test failed: two links made in
the same second were listed in random order. That was a bug in the server; it is fixed (D171).

## The protocol as built

- **Keys.** The seed gives each pin a signing key, a root key and an owner key.
  A child's key is derived from its parent's key, its name and an epoch. So a directory's
  key opens all below it, and nothing leads up or sideways.
- **Same path, same bytes, same blocks.** Encryption is deterministic for a path in a pin.
  A renamed directory is sealed again.
- **Proof for one path.** A signed version commits to the root block, and each
  directory block carries its children's CIDs in clear, without names. Someone with one
  folder's key checks the chain of hashes from the pin ID down to their folder.
- **A share link** is `https://<instance>/s/<token>`, 256 random bits. Two
  derivations give a lookup ID and a wrapping key. The owner signs a grant: lookup ID,
  wrapped key, expiry, window. The server stores the grant and never the token.
- **Two ways to read.** A request to the link's address carries the token, and
  the server opens the pin for that one answer. `kunai get` and `git clone`
  send only the lookup ID and open it on the reader's machine.
- **Owner's notes.** The list of links, their labels and paths, and what the secret
  scan found are sealed with the owner key.

## Each requirement, and what shows it

Rust tests are in `crates/*/tests`: `links` means
`cargo test -p kunai-server --test links -- <name>`. Browser tests are run as
`scripts/browser-test.sh tests/browser/<name>.cjs`.

| Requirement | Shown by |
| --- | --- |
| No public pins, no flag anywhere | `cli`: `no_flag_makes_a_pin_public`; `e2e`: `protocol_1_records_are_refused`; `m5-web` |
| Old data is refused, never misread | `e2e`: `an_index_made_by_an_older_kunai_is_refused`, `a_backup_that_cannot_be_read_replaces_nothing`; `vectors`: `protocol_1_is_refused_with_a_clear_message` |
| No token or unwrapped key on disk, in a log, an error or a metric | `links`: `nothing_secret_is_stored_or_logged` searches the index, the block store and the log for the tokens and keys of a full run, as bytes and as text |
| Link paths are not in the access log | the same test; the log has the route's pattern only |
| No request lets the server read a pin without a grant | `git`: `the_helper_never_sends_a_token_or_a_key`; `m6-links` searches every request of the author's browser |
| Decrypted answers are not cacheable and send no referrer | `links`: `a_link_opens_a_text`; `m4-passkey` |
| No names, git IDs or titles outside sealed data | `repos`: `names_are_never_stored_in_the_clear`; `s5-folder`, `m7-repo` (requests) |
| User bytes are never active | `links`: `user_bytes_are_never_active`; `m7-repo` |
| No other host, strict policy | every browser test; `s5-shell` prints the policy |
| A subtree key opens its subtree, fails on sibling and parent | core: `a_subtree_key_opens_its_subtree_and_nothing_else` |
| Unchanged files keep their blocks | core: `unchanged_files_at_unchanged_paths_keep_their_blocks`; `repos`: `versions_cost_what_changed` |
| A subtree is checked from the signed version | core: `a_subtree_is_proved_from_the_signed_version_without_other_keys`; `m6-links` |
| The CLI and the browser build the same tree | `s5-folder`, by the git tree ID, since two pins never share blocks |
| Expired and revoked links | `links`: `expired_and_revoked_links_never_existed`, `ended_links_are_swept` |
| The first-use window | `links`: `a_window_starts_at_first_use`; `m6-links` |
| A folder's link cannot reach a sibling | `links`: `a_link_to_a_folder_reaches_only_it`; `m6-links` |
| Kill at each step of create and revoke | `links`: `a_kill_at_any_step_leaves_a_link_whole_or_absent` |
| The token never leaves the machine with `get` and `clone` | `links`: `the_token_never_leaves_the_machine` |
| The owner lists links; only the owner reads labels | `links`: `the_owner_lists_a_pins_links` |
| Limits by plan, on reads and on misses | `links`: `links_are_limited_by_plan`, `reads_and_failed_lookups_are_limited` |
| Unpinning or a removal deletes grants | `links`: `removing_a_pin_removes_its_links` |
| A pin's own address says only that it is private | `m5-web`: the same page and text for a real pin, a path in it and nonsense |
| `kunai share`, `links`, `unshare`, `get`, `verify` | `cli` |
| Clone and fetch by link, read-only | `git`: `clone_with_a_share_link_and_fetch_until_it_is_revoked`, `a_push_to_a_share_link_is_refused`; `s2-git` |
| What `publish` leaves out of a folder | `cli`: `a_folder_leaves_out_what_is_not_source`; `s5-folder` |
| One main button; no link before it is pressed | `m6-links` |
| The panel, New link, Revoke, "turned off" | `m6-links`; by keyboard alone in `s5-shell` |
| The secret warning at pin time and again at share time | `m6-links`; `cli`: `secrets_are_asked_about_when_a_link_is_made` |
| Official pins by link, badge only from the file | `scripts/official-test.sh` |
| The key shown twice in a repository's author line | `m6-links` checks the author line; `docs/screens/AppRepo.png` |
| Both themes, phone width | `s5-screens` |

## What a key per folder costs

The Go repository at one commit: 16,818 files, 161.8 MB. Medians of five; ranges and samples in
[docs/performance.md](../../../docs/history/performance-sessions-3-to-8.md#a-key-per-folder). "Start" is the code this session began
from, measured again on the same machine just before the new code.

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


## Screens with no artboard

Built in the style of the canvas: `AppLandedLink` (the link after "Copy
share link"), `AppShare` and `MShare` (the New link form), `AppShareSecret` (the
warning before a link is made) and `MLinks` (the panel on a phone). The list of
links in `AppOpen` replaces the canvas's one link with "New key" and "Turn
off". `AppLocked` is now what anybody but the owner sees at a pin's own address,
and has no field for a key. `AppGone` is now seen by the owner of an unpinned pin only:
a reader's link is deleted with the pin and shows "turned off".

## What did not work as the instructions assumed

- **The path of a grant is sealed.** The instructions list "path" as a part of the grant.
  A path in clear is a file name outside sealed data, which a hard rule
  forbids. The path is in the grant, for the token's holder and the owner only.
- **Following the latest version needs a key that stays.** A link to a folder
  works for as long as that path exists. If the folder is renamed the link
  dies, and answers as if it never existed.
- **Someone who opened a link may keep the key.** Revoking stops the server.
  Whoever used `kunai get` or `git clone` holds that path's key and can open later
  versions of it if they can get the encrypted blocks, which `/api/v1/blocks` and IPFS
  give to anyone who knows a CID. The panel says so when it revokes. Re-keying
  a folder is the answer; the epochs for it are in the format, and building it was not
  small, so SPEC.md describes it.
- **"The server never stores a token" has one exception, by the operator's hand.**
  The file of official pins holds their links, as instructed. They are for everyone.
- **A failing test first, not for everything.** Milestone B's tests were written first and
  seen failing. Milestone A's code came before its tests. Milestone C's CLI tests
  were written first but not run until the code was there. In milestone D the
  main browser tests were written with the pages, not run before them.
- **The browser's older check was blind to folder uploads.** Playwright does not record a
  body sent as a Blob. No test before this one had looked inside. It now does, and
  found nothing in the clear.

## Bugs found on the way

- The access log repeated a token pasted into another route's address. It now has patterns only.
- At `RUST_LOG=debug` the HTML sanitiser logged decrypted text. Libraries stop at `info`.
- `restore --force` moved a good index away before finding the backup unreadable.
- The new checkbox and label field had no visible focus. The keyboard test caught it.
- The secret scan looked for links that no longer exist, not for share links.
- `kunai share` after a rollback told people to use `--accept-rollback`, which it did not have.
- Links made in the same second were listed in random order.
- The benchmark showed `git push` asking for each changed directory twice. Now once.

One mistake of mine: a stray command removed `tests/e2e.rs` from the working tree and
replaced `/dev/null` in this container. Both were put back; nothing was lost.

## Stubbed or incomplete

- Re-keying a folder is described, not built.
- The server refuses new pins when its disk is over 90% full. In this container that happens with
  about 25 GB still free, so keep more than that free when you repeat the tests here.
- An owner cannot see a link's address again after making it. They make another.
- On a link's page, a removed newest version is not in the list of versions until a
  newer one exists. The signature panel says that it was removed.
- The two scale tests are not part of `verify.sh all`. I ran both on the same commit and they passed:
  `scripts/git-scale-test.sh` (10,000 files: clone 7.8 s, push of one commit 0.18 s) and
  `scripts/scale-test.sh`.

## Verified only offline

- IPNS and blocks through an offline Kubo in Docker. No public gateway or peer was used.
- `scripts/exit-test.sh` was changed for the new protocol and needs a server with a public IP.
- The Compose file was run on this machine only. It has no proxy; keeping `/s/` out of a
  proxy's own log is described in docs/self-hosting.md and not tested.
- Passkeys with Chromium's virtual authenticator.

## What this says about the things not started

- **The account pin and the index (session 7).** An account pin can be an ordinary
  pin at a reserved index, sealed with the owner's keys. The index is needed: the list of
  pins is found by trying derivation indexes, and titles need a block for each pin.
- **Favorites.** A favorite of someone else's pin is a share link, so it is a token. It must
  be sealed in the account pin and must never reach the server's tables.
- **Profiles, and publishing a key openly.** An official pin is already this: a
  link with no end in a public place. A key published in a signed record would let
  anyone read without the server, at IPFS gateways too, and could never be taken back. Records
  are decoded strictly, so it needs a field of its own and, for old clients, a new schema number.
- **Counting views.** The server knows when a grant was last used, not how often, and it
  writes that at most once a minute. A count belongs in the grants table. It cannot see
  reads from IPFS or opened from blocks already fetched.
- **Running pin HTML.** It needs another origin. The page may not be told the token in its address
  or a referrer, so the frame should be handed bytes the browser has checked, not a link.
- **Caching link answers at the edge.** Everything under `/s/` is `no-store`, and an edge would
  hold decrypted text and tokens as cache keys. Blocks and grants fetched by lookup ID are
  ciphertext; blocks are cached already. That is where an edge helps.

## What you need to do by hand

- Set your proxy or CDN not to log or cache `/s/` (docs/self-hosting.md).
- Start from an empty data directory: a protocol 1 index is refused.
- Run `scripts/official-pins.sh` again: the file needs a `link` for each pin.
- Run `scripts/exit-test.sh` on a server with a public IP.
