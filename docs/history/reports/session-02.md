# Kunai iteration 2, session 2: the git bridge

Plain git can now clone a pin, fetch new versions and push new commits,
with every object verified. `git-remote-kunai` (a new crate and binary) is
a git remote helper for `kunai://<instance>/<pin id>`. History is built on
kunai and never imported. Work followed the session's order: milestone 0
(the plan bypass), A (clone and fetch) and B (push), one commit each. No
record format, encoding rule or link format changed. Choices and
departures are D97 to D105 in [DECISIONS.md](../../../DECISIONS.md); the exact
mapping between kunai records and git objects is in [SPEC.md](../../../SPEC.md),
"The git bridge".

Same environment as before: a cloud sandbox, Kubo offline in Docker, the
local-disk block store, no cloud accounts. git 2.43.

## How to check it

```bash
scripts/setup.sh
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all          # every gate so far, then s2 (this session)
scripts/verify.sh s2           # this session only
scripts/git-scale-test.sh      # session 1's 10,000-file repository through git; writes target/git-scale-report.json
```

**Preflight.** Before any code was written: `verify.sh all` passed (the
first run failed once in a load-sensitive M3 test and passed on a rerun;
see D98), `scripts/scale-test.sh` passed, and the inspection checks held:
version records carry `tree` and `meta.git`, tree entries carry a git ID,
and `kunai-core` has tested blob, tree and commit ID functions
(`git_ids_match_real_git`). The last `verify.sh all` of this session
passed after the last change.

## What works, and the command that shows it

| Milestone | What | Command |
| --- | --- | --- |
| 0 | An unclaim is refused when the pin would be over the default plan; a claim (including one that moves a pin between accounts) is refused when it would put the receiving account over its plan. The error names the plan and the limit and says what to do. The review's reproduction (publish 5 MB under an 8 MiB account, unlink, repeat) now stops at the first unlink. A claim for an unpublished pin is not counted among the account's pins. Every path that changes a pin's plan without a publish is listed in D97 | `scripts/verify.sh s2` (first step), or `cargo test -p kunai-server --test repos -- unclaim_cannot_park claims_check_the_receiving unpublished_claims plans_limits_and_downgrade` |
| A | `git clone` and `git pull` of repository pins and single-file pins (`pin.<ext>`); every block, signature, tree ID, commit ID and blob ID checked before one pack is indexed; objects byte-identical to git's own (a tree rebuilt by git from the checkout has the same ID; `git fsck --full --strict` passes); parallel block fetches, unchanged directories skipped; private pins as owner (seed) and reader (`KUNAI_LINK_KEY` or `#k=`); a fetch after a revocation fails with the old key and works with the new one; a removed version becomes a shallow boundary with equal IDs before and after; a corrupted block fails the fetch and writes nothing; clones from the instance and from Kubo's gateway have identical commit IDs | `scripts/verify.sh s2`, or `cargo test -p git-remote-kunai` (with `KUNAI_TEST_KUBO` and `KUNAI_TEST_GATEWAY` for the gateway test) |
| B | `git push` to `main`, one version per commit, author, committer, extra headers and message stored as raw bytes: a round trip keeps every commit ID, with a `gpgsig` header, non-UTC time zones, a multi-line message, an executable, a symlink, a binary file, a 3 MiB file, nested directories, a directory turned into a file and a file into a directory, a mode change and deletions. Only changed blobs and the trees above them are built and staged. Refused with the rule named and nothing published: merge commits, other branches, tags, deleting `main`, force pushes, submodules, non-NFC names, names equal ignoring case, a message over the record cap, a file over the plan. A new pin takes one parentless commit; a longer history is refused with the `kunai publish <dir>` advice. A push of twelve commits against a tight rate limit is paced; cut short, it resumes. A pin made in the browser is cloned, pushed to with the browser's own key, and shows the pushed version verified in the page; a browser version then arrives with `git pull`. A CLI update arrives with `git pull`; a CLI single-file pin takes pushes. The helper never sends a link key, a content key or the seed: every byte of its requests is recorded through a relay and searched for them | `scripts/verify.sh s2` |

## Baseline times (session 1's synthetic repository)

`scripts/git-scale-test.sh`, release build, loopback HTTP to an in-process
server on the local disk, no Kubo, 4 CPUs. The repository is session 1's
generator unchanged: 10,000 entries, about 200 MiB, a 50 MiB binary, 40
files over one chunk, 4 symlinks.

| Operation | Seconds |
| --- | --- |
| `git clone` (one version, 200 MiB) | 8.65 |
| `git push` of one commit changing 10 files | 0.52 |
| `git pull` of that version | 0.41 |
| `git push` of 10 commits of 10 files each | 0.96 |
| `git pull` of those 10 versions | 0.42 |
| `git clone` of all 12 versions | 8.32 |

For comparison, session 1's `kunai get -o` of the same repository took
5.2 s and its first publish 7.4 s (`target/scale-report.json`). The
clone writes every object whole (no deltas) into one pack and computes
every git ID; performance work is session 3.

## Stubbed or incomplete

- Out of scope, as instructed: CAR streams, batch publishing, performance
  work beyond parallel fetches, branches, merges, tags, forks, pull
  requests, SHA-256 repositories.
- A push to a pin whose latest version was removed is refused as not a
  fast-forward: `main` names the newest version that remains, and git
  does not have the removed version's commit (D105).
- A single-file pin cannot become a repository by a push, and a push to it
  cannot change its title, media type or language (D105).
- A new pin created by `git push` is not linked to an account; run
  `kunai claim` (D105). There is no git-side way to choose a fresh pin ID:
  the URL must name one the seed makes.
- The pack the helper writes has no deltas; `git gc` repacks.
- The instance sends no `Retry-After` on a 429; the helper backs off on
  its own (D104).
- Concurrent publishes of two pins of one account can both pass the
  account total (pre-existing, D97).
- `cargo fmt --check` fails across the whole workspace, as before this
  session: the project has never been formatted with rustfmt, and the new
  crate follows the existing style.

## Verified only offline

- The gateway clone was tested against Kubo offline in Docker, which holds
  every block and the IPNS record because the local instance put them
  there. A public gateway, whose IPNS answer can lag or be missing, was
  not tried.
- All times are loopback on one machine; a real instance adds latency per
  request (16 parallel block requests on fetch; sequential staging on
  push).
- The browser check ran in headless Chromium only.
- HTTPS for `kunai://` URLs is implemented but every test used loopback
  HTTP.

## Departures and choices (see DECISIONS.md)

- Capabilities `fetch`, `push` and `option`, not `import`/`export`, because
  fast-import and fast-export cannot reproduce raw commit bytes (D99).
- `kunai://` means HTTPS, except for loopback hosts; `KUNAI_GATEWAY` selects
  a gateway by environment, not URL (D100).
- `main` follows the newest stored version; history stops at the most
  recent removal (D101). A fetch writes nothing unless everything verified
  (D102).
- A version's title is the commit subject; `created` is the publish time
  (D103). `kunai-core` gained `git::parse_commit` and
  `build::prepare_publish_commit`, and a clear error for a version record
  over the cap; no format changed.
- All checks before any publish (D104).
- The committed browser WASM (`kunai_wasm_bg.wasm`) was rebuilt: the
  `kunai-core` additions are compiled into it, and the gate requires the
  committed asset to equal a rebuild. 1,825,843 to 1,826,275 bytes; the
  JavaScript glue is unchanged. The first final `verify.sh all` caught
  this; it passed after the rebuild.
- "Pushing to a pin created in the browser": the browser makes only
  single-file pins, so push accepts commits that keep the pin's one file
  (D105).
- Milestone 0's test fixture first made five identical files, which hid
  the bypass by deduplication; fixed and noted (D97). The first preflight
  run failed in a load-sensitive test (D98).

## What you need to do by hand

- Review this session; the next one starts after the review.
- Install the helper where you use git: `cargo install --path
  crates/git-remote-kunai` (git 2.36 or later).
- Try a clone through a public IPFS gateway once kunai.io publishes IPNS
  records to the network.
- Decide whether the instance should send `Retry-After` on 429s, and
  whether git-created pins should be linked to the pusher's account.
- Everything under "What you need to do by hand" for session 1 below still
  applies.
