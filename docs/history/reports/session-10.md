# Kunai iteration 2, session 10: a pin is a whole git repository

A pin now holds a complete git repository of one owner: branches, tags, merges, submodules, any other ref, and an existing repository
pushed with all of its history. Branch `claude/whole-repository-cbmole`, from the default branch, which holds sessions 1 to 9 and PR #3
(merged after session 9). Choices are D266 to D286 in [DECISIONS.md](../../../DECISIONS.md); the design is
[History as a graph](../../../SPEC.md#history-as-a-graph) in SPEC.md, which was written before the code.

All six milestones are built. **Two targets are not met.** A clone of flask's whole history takes 6.9 times as long as git's, not 5. And of 18 operations by the owner two are not within 10% of
what they were: the first publish of a small pin (15% slower at the median, on noisy samples) and one page (12%, 0.4 ms).

## How to check it

```bash
scripts/setup.sh
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all      # or s10, this session's gate alone
scripts/import-test.sh https://github.com/pallets/flask
```

**Result:** every gate passed on Linux on `634a07a`, and not as one run of `verify.sh all`. That run passed from lint to s7 (367 tests in debug, 361 in release, 14 fuzz targets) and stopped in s8:
kunai's own limit of a 90% full disk, which counts what this container may not use as taken, refused new pins with 25 GB left. After deleting build output, s8, s9 and s10 passed one after the other on
the same commit. What was committed after that is this report and four documents. (Earlier runs found test code that was behind the new formats; it is listed under "Checks that were changed".)

**CI does not run.** GitHub starts no job until the account's billing is settled, as in session 9. Everything here was checked by
`scripts/verify.sh` on Linux and by nothing else.

## The design as built

- **Versions form a graph.** A version names its parents by hash, as many as the commit has, and is found by hash. The number
  is the order of arrival; it is for display and for addresses. Nothing follows from two numbers being neighbours.
- **The head record carries the names.** It is signed by the pin's key, and has for each name a *handle* (16 bytes derived from
  the pin's root key) with the version it leads to, and one sealed list with the real names, tag objects and the default branch. The
  server sees how many names there are and which versions are tips. It cannot tell a branch from a tag.
- **How the holder of one folder's key finds what a link follows:** the link's grant holds the handle of that one name, sealed under the token.
  The reader looks it up in the signed list. They see that other handles exist, and nothing about them.
- **Writers take turns.** A head names the head it replaces. The second of two writers is refused, reads the new head, applies its own moves to it
  and sends again: fine for different branches, "fetch first" for the same one.
- **Nothing is lost.** What a forced push or a deletion leaves behind goes on a signed list (`kept`) in the same head. Only `kunai prune`
  and `kunai unpin` remove versions, each with a command signed for it.
- **Re-keying belongs to the pin, not to a branch.** The signed list of re-keyed paths holds on every branch: whoever builds a version, on whatever
  branch, first raises what is under an older key. So the old key opens nothing made afterwards anywhere. A branch that has not
  moved keeps its old tip, which the old key opens as before.
- **Only the head record and the versions names point at** (each with its root tree) are announced to IPFS. A stranger's node walks from a tip to its parents over HTTPS from
  the provider it found (session 8's route).
- **Old pins need nothing from their owner.** Records of schema 2 are read as they were signed, as a pin with the branch `main`. The first change puts a schema 3 head on top.
- **A history travels in few streams.** A push sends versions in batches and goes on where it was cut; a clone gets many versions in one
  stream, each block once.

New schema numbers: version record, head record and share-link grant are 3; the account pin's list is 2 where it holds branch or tag counts.

## Measurements

In full, with how to repeat them: [docs/performance.md](../../../docs/performance.md#a-whole-repository). One 4-core cloud machine, loopback.

| flask: 5,607 commits, 1,738 merges, 69 tags, 4 branches | Result | Target | |
| --- | ---: | ---: | --- |
| Import to a new pin | 20.3 s, 138 MiB of memory | 10 min | met |
| Growth with the number of commits | 3.0, 3.6, 3.8, 4.2 ms a commit in four steps; the later ones change larger files | in step | met |
| Clone | 4.85 s against git's 0.70 s: **6.9 times** | 5 times | **missed** |
| Push of one new commit | 0.10 s | 2 s | met |
| Stored | 198.0 MiB against 12.1 MiB in git's pack: 16.4 times | none | |

| A 1 GiB file, three commits on two branches | Time | Memory | |
| --- | ---: | ---: | --- |
| Push | 17.4 s | 45 MiB | 1,030 MiB stored for the three versions |
| Shallow clone | 40.0 s | 121 MiB | 1,032 blocks read |
| Full clone | 98.6 s | 120 MiB | 3,083 blocks read, 4.2 GiB on disk: git has every version whole |

| Against the code before this session | Small pin | Go repository |
| --- | ---: | ---: |
| First publish | **+15%** | -15% (both sides vary from 4 to 10 s) |
| `kunai update` / `git push`, 10 files | +2% / +1% | +4% / +5% |
| `git push`, 10 commits | +6% | +8% |
| Clone / fetch / `kunai get` | +3% / -2% / -7% | -1% / +3% / -3% |
| Repository page / deep directory | -8% / -8% | **+12%** (2.9 to 3.3 ms) / +3% |

Every operation through a share link is within 10%. Of the 25 ms that a small first publish takes longer, 2 to 3 ms are ours (reading back the names); the rest is the upload, whose code did not
change and whose time varies by more than that from round to round with the old code alone.

## Each requirement, and what shows it

`names` and `account` are test files of `kunai-core`; `refs`, `git`, `big` of `kunai-cli`; `graph`, `data`, `transfer`, `kubo_queue` of `kunai-server`.

| Requirement | Shown by |
| --- | --- |
| **First:** the re-key memory check proves flatness, with headroom | `big`: `rekeying_a_larger_file_takes_no_more_memory`. With a re-key made to hold every block it fails |
| **Formats:** old records stay valid, an old pin is a pin with one branch, its links work | `names`: `a_pin_from_before_has_one_branch`; `data`: `data_from_the_start_of_this_session_is_brought_up_to_date`, on data and links written by an older kunai |
| **Names** never leave sealed data | `refs`: every byte its clients send passes a relay, and no name may be in it, nor in the server's files; `names`: `names_are_sealed_and_bound_to_the_record`; `s10-refs.cjs` for the browser |
| Every move is signed, and checked by every reader | `names`: the same test, with six kinds of wrong records that the owner signed |
| **A** Any number of parents; numbers are no line; addresses with numbers work | `names`: `a_merge_is_a_version_with_the_commit_id_git_gives_it`; `graph`: `numbers_and_links_over_branches` |
| Two pushes at once: other branches, the same branch | `refs`: `pushes_at_the_same_time` |
| A kill at each step | `refs`: `a_push_killed_at_any_request` (the client); `graph`: `a_kill_at_any_step_of_a_push`, `a_kill_at_any_step_of_a_prune` (the server) |
| Everything reachable is held; the rest stays and counts; prune alone removes it, signed | `refs`: `prune_removes_what_no_name_leads_to_and_nothing_else_does`; `graph`: `what_a_prune_is_refused_for`, `a_rebuilt_index_has_the_whole_graph` |
| Only tips are announced; a stranger walks from a tip | `kubo_queue`; `scripts/stranger.sh`, on Kubo 0.41.0 and 0.43.2 |
| Re-keying when branches differ | `names`: `a_rekey_holds_on_every_branch`; `refs`: `a_default_branch_from_before_a_rekey`, `a_link_to_a_branch_from_before_a_rekey` |
| Limits by plan | `graph`: `plans_limit_names_and_versions` |
| **B** The test matrix through two clones | `refs`: `branches_merges_and_tags_through_two_clones` (branch, merge with and without fast-forward, octopus, criss-cross, plain, annotated and signed tags), `forced_pushes_and_the_default_branch` (both kinds of branch, delete, rename), `a_branch_whose_base_the_remote_lacks_and_unrelated_ones`. Each push also goes to a plain bare repository, and names and objects must be the same; every clone passes `git fsck --full --strict` |
| Signed commits keep their IDs | `refs`: `signed_commits_and_odd_ones_keep_their_ids` |
| A fetch takes only what it needs | `refs`: `a_fetch_takes_what_it_lacks_and_no_more`, which counts versions and blocks |
| `--depth` and deepening, with no change of format | `refs`: `shallow_clones_deepen_and_push` |
| Submodules | `refs`: `submodules_are_pointers`; `names`: `a_submodule_is_a_sealed_pointer` |
| Notes and invented refs | `refs`: `other_refs_round_trip_and_are_fetched_when_asked` |
| A large file in history, in flat memory, unchanged pieces once | `big`: `a_large_file_with_a_history` |
| **C** All of a history to a new pin, resumed after a cut | `refs`: `an_existing_repository_goes_to_a_new_pin`; `git`: `a_new_pin_starts_with_a_whole_history`; `scripts/import-test.sh` compares every ref and object |
| **D** Links that follow a branch, a tag, a version; deleted means ended; curl | `refs`: `links_follow_a_branch_a_tag_or_a_version`, `a_share_link_shows_one_branch` |
| `--branch`, `--tag`, `--version`; `kunai branches`, `kunai tags` | `refs`: `commands_take_a_branch_a_tag_or_a_version` |
| **E** Switcher, tags, history with merges, compare, what a link follows, no name in a request, both themes, phone width | `tests/browser/s10-refs.cjs` (12 checks) |
| The list of pins shows branches and tags | The same; `account`: `a_repository_is_listed_with_its_branches_and_tags` |
| **F** Mirroring | [docs/mirroring.md](../../../docs/mirroring.md), [the example](../../../docs/examples/kunai-mirror.yml); `refs`: `the_mirroring_example_mirrors` runs the push line of that file |

## Screens with no artboard

The canvas has none for branches. These follow the look of the nearest one (pictures come from `KUNAI_SCREENS=<dir> scripts/browser-test.sh tests/browser/s10-refs.cjs`):
the branch and tag switcher; the count beside it; the history of a branch with merges marked; the compare page; "What it follows" in the link form; "No such branch or
tag"; and the counts in the list of pins. An address for "this file on this branch" is `/p/<pin>#@<branch>/<path>`: a browser never sends
what is after the `#`, so an owner can send it to their other device and the server sees a visit to the pin (D285).

## What did not work as the instructions assumed

- **The clone target is missed.** See the numbers. What was tried is in D284.
- **The last measurements cannot be compared with.** Session 8's were taken on a 14-core Mac. The default branch's code and this one were measured in turns on this machine instead.
- **The reserved form for submodules could not be used.** It put the commit's ID in the clear part of a tree block. It is a sealed block now (D273). Nobody ever wrote the old form.
- **The first real repository was refused.** flask's history holds five trees with an old, odd file mode. kunai now keeps it (D283). A client from before this session cannot open such a tree.
- **A link made after a re-key cannot check its first commit by itself,** because a commit's ID covers its parents, which that link may not read. The version now says what those IDs are, and the clone is shallow there (D276).
- **A re-keyed branch gets one more commit, made by kunai,** when it becomes the default or is shared before anybody has pushed to it (D277).
- **The mirroring workflow cannot run yet.** kunai's repository is private and has no release, so a runner has nothing to install. Its push is tested here, not on GitHub.
- **A tip's root tree is announced too,** beside the tip itself, as before this session, so that a gateway finds the files.

## Bugs found on the way

- `kunai` commands did not take the `kunai://` address that `kunai new` and git use.
- `history --path` and `diff` compared a version with the number before it, which can be on another branch (D281).
- A command that listed an own pin read its head and record twice.
- `git push` started six `git` programs where it had started two. It starts one (D286).

## Checks that were changed, and why

- `big.rs`: the re-key check measures growth instead of one limit (D266), as asked.
- `git.rs`: `a_new_pin_starts_from_one_commit` is now `a_new_pin_starts_with_a_whole_history`; `refused_pushes_publish_nothing` no longer expects merges, tags and second branches to be refused;
  `push_after_the_latest_version_was_removed` follows the new rule; `a_push_of_several_commits_is_one_batch` counts one request more, for the names; `clone_and_fetch_by_stream` expects one stream for two versions (D284).
- `transfer.rs`: a batch may start a pin; one whose first version is left out is 400 and not 409.
- `e2e.rs`: the cap of a head record is 1 MiB. `repo.rs`, `vectors.rs`: records that must be of schema 2 say so.
- `kubo_queue.rs`, `e2e.rs`, `repos.rs`, `scale.rs` with a real Kubo, and `m3-e2e.sh`: they expected Kubo to hold every version. They now check that it holds the tip and
  does **not** hold an older version. `m3-e2e.sh` puts the older record in Kubo itself where it plays a node that has fetched the whole pin.
- `browser-test.sh`: the server of `s10-refs.cjs` allows more changes to one pin in a row (`KUNAI_RATE_PIN_BURST`). The test pushes, makes links and re-keys one pin within seconds, and ran into the limit.
- The fuzz targets did not compile with the new formats, which only the full gate showed. They do now, and a target for the sealed names is new. The run was 30 seconds a target, not the 11 minutes of session 9.
- `account.rs`: "newer than I know" is schema 3 now. `names.rs`: a name that is gone reads as a link that ended.
- `refs.rs`: `a_fetch_takes_what_it_lacks_and_no_more` was written against one stream per version and now counts versions and blocks, which is stricter.

## Verified only offline

- One machine, loopback, offline Kubo. MinIO was built from its source at the version `scripts/minio.sh` names, because this network does not reach the image's registry. `stranger.sh` is a closed network of its own with a real DHT of a few nodes.
- No GitHub runner, no public gateway, no CDN, no browser but Chromium, and phone width instead of a phone.

## What this says about the things not started

- **A second person who pushes to a branch.** Three things are tied to one key today, and all would have to change.
  *Signing:* versions, the head record and the IPNS record are signed by the pin's key, and every reader checks that. A second writer needs a key of their own, and the head
  a signed list of who may move which handle; versions would carry their author's key. *Order:* IPNS has one key, so either the owner's device
  countersigns, or the instance keeps a log of moves that readers replay, and then it can withhold one. *Reading:* a writer has to build trees, so
  they need the keys of the paths they change, and the names key to merge names. Re-keying then has to reach them. What helps already: `replaces` makes any two writers take turns, a
  move is "this name from A to B", and handles let a rule speak of a branch without naming it to the server.
- **Forks between owners.** Blocks are sealed under the pin's own keys, so a fork stores everything again. A fork that shares blocks needs a
  way to name another pin's version as parent together with the key for it. The commit IDs would already match.
- **Pull requests.** Need a fork, or a second writer for `refs/pull/*`. The compare page is the reading half: it works on any two versions the reader has keys for.
- **Review and issues.** Comments must point at a commit and path, which are sealed; so they are sealed content too, by several authors: the second writer again.
- **CI hooks.** The server knows that a handle moved and could say so without a name. A runner needs a seed or a link to read; a link that follows one branch is enough and can be ended.
- **Merging or editing in the browser.** The browser already seals, signs and brings one branch up to date after a re-key. A merge needs the merge base (the walk is there) and a three-way merge of text.
- **Compression between versions.** This is what the stored size below says: git's pack is 16 times smaller. It must happen before sealing, and a delta
  against another version ties the two together: prune, unpin and links to one version would all have to follow it.
- **Packing small blocks.** Most of a clone's time is per block (hash, open, one row, one read), not per byte. flask has 26,617 blocks of 7.6 KiB on average. Packs
  would help a clone more than compression would, but a pack that spans paths breaks sharing one folder, and one that spans versions breaks storing a file once.

## What you need to do by hand

1. Settle GitHub's billing, or CI stays off. The new gate is in the matrix.
2. Set `names_per_pin` and `versions_per_pin` in your plans file. The numbers in `deploy/plans.example.toml` are guesses. A repository with 5,600 commits needs as many versions.
3. A server of this session refuses old clients that push to a pin with branches. Upgrade the CLI and the server together, the server first.
4. Everything open in session 9 stays open, above all a review of the cryptography. [The brief](../../../docs/crypto-review-brief.md) now covers handles and sealed names too, with a ninth question.
