# Kunai iteration 2, session 1: repositories

A pin can now hold a whole repository: any number of files of any size,
text or binary, each version a snapshot of the tree. Built in the order the
session asked for: milestone 0 (rollback detection), A (the protocol, in
kunai-core), B (uploads and storage), C (serving, CLI, web) and D (the
scale test). Each milestone ended with passing tests and a commit. Choices
the instructions left open, and the places where they were departed from,
are D71 to D96 in [DECISIONS.md](../../../DECISIONS.md). [SPEC.md](../../../SPEC.md) describes
everything built: Repositories, Uploading and Storing a repository, Plans and
accounts, Serving a repository, the web client and the CLI.

Same environment as iteration 1: a cloud sandbox, Kubo offline in Docker,
the local-disk block store, no cloud accounts.

## How to check it

```bash
scripts/setup.sh                      # tools for a fresh sandbox (README.md, "Sandbox notes")
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all                 # iteration 1 gates, then i2m0, i2b, i2c
scripts/scale-test.sh                 # milestone D, release build, ~1 minute; writes target/scale-report.json
```

The preflight checks passed before any code was written: `verify.sh all`,
the shared-block tests and the canonical-URL test. The last full
`verify.sh all` run passed after the last change of this session.

## What works, and the command that shows it

| Milestone | What | Command |
| --- | --- | --- |
| 0 | The CLI and the browser record the head sequences they publish, refuse a rolled-back head, and accept one only when asked (`--accept-rollback`, a confirm in the browser) | `scripts/verify.sh i2m0` |
| A | Tree blocks, chunked files, large directories in parts, private sealing with a deterministic nonce, git blob, tree and commit IDs, names (NFC, case-insensitive uniqueness), path verification, updates that rebuild only changed paths. Test vectors for every rule, reproduced by the independent Python generator, git object IDs included; the same vectors pass under wasm32 | `scripts/verify.sh 1`, `cargo test -p kunai-core --test repo` |
| B | Staged upload (`have`, `stage`, publish naming the root) signed by the pin key and bound to the origin; checks at publish that walk only new blocks; held counts that follow links (schema 3, migrated from a real schema 2 index); unpin through a GC queue that survives restarts; Kubo batches and recursive root pins; plans from a config file; accounts and claims; usage; enforcement and downgrade; operator `plan set/list/usage`; deny, reindex, backup, restore and resync with trees | `scripts/verify.sh i2b` |
| C | Paths under any version link, listings, JSON, tar bundles, content types, ranges, caching; the CLI on directories (`.git`, `.gitignore`, parallel upload of only what is missing, progress, resume, `get -o`, `history --path`, `diff`, secret scanning of every text file); the repository browser with a verified panel and private repositories opened only in the browser | `scripts/verify.sh i2c` |
| D | 10,000 files, 200 MiB, 20 more versions, unpin of a middle version, reindex, backup, restore, a private copy across a revocation; the same repository refused on the free plan | `scripts/scale-test.sh` |

The rule "every operation on a version costs in proportion to what changed"
is tested, not only argued: `versions_cost_what_changed` (repos.rs) and the
scale test count block-store reads, writes and deletes and index rows per
version and per unpin.

## Scale test (milestone D)

`scripts/scale-test.sh`, release build, against offline Kubo, on the
sandbox (4 cores, 15 GiB of memory, local disk, client and server on one
machine over loopback). The repository: 10,000 entries in four
levels of directories, 198.6 MiB: 9,994 generated files (40 of them
1.5 to 2.5 MiB, the rest 2 to 12 KiB of text), a README, one 50 MiB binary
and four symlinks. Published on the pro plan through a claimed account.

| Step | Time | Result |
| --- | --- | --- |
| Version 1 | 7.1 s | 11,263 blocks, 199.9 MiB uploaded |
| Versions 2 to 21, 10 changed files each | 0.46 s average | 35 to 40 blocks, 84 to 120 KB each (version 5: 1.1 MB, one 1 MiB chunk of the 50 MiB binary) |
| Unpin version 11 | 0.52 s | 5 blocks deleted: exactly the blocks no other version uses; every other version's blocks kept, in the store and in Kubo |
| Reindex from the block store | 1.0 s | the same held counts, row for row |
| Backup | 1.4 s | 210.5 MiB |
| Restore into a new data directory | 1.1 s | then `get -o` of version 21 from the restored server: 4.1 s, every block verified |
| Private copy | 7.4 s | round-trips byte for byte; after a revocation the next version uploads 38 blocks and opens only with the new key |
| Same repository, free plan | seconds | refused before upload (50 MiB file over 25 MiB; without it, 150 MiB over 100 MiB per version), and the server refuses to stage more than 100 MiB |

Per version (block-store counters inside the server; "asked" is CIDs
queried with `have`):

| Version | Blocks uploaded | Bytes | Asked | Store writes | Store reads | Seconds |
| --- | --- | --- | --- | --- | --- | --- |
| 2 | 35 | 86,334 | 256 | 37 | 98 | 0.39 |
| 3 | 39 | 108,670 | 296 | 41 | 110 | 0.36 |
| 4 | 36 | 118,797 | 266 | 38 | 101 | 0.39 |
| 5 | 36 | 1,142,338 | 298 | 38 | 149 | 0.63 |
| 6 | 40 | 113,183 | 307 | 42 | 113 | 0.43 |
| 7 | 37 | 96,748 | 277 | 39 | 104 | 0.43 |
| 8 | 39 | 86,966 | 297 | 41 | 110 | 0.46 |
| 9 | 36 | 119,012 | 266 | 38 | 101 | 0.46 |
| 10 | 39 | 98,657 | 297 | 41 | 110 | 0.51 |
| 11 | 35 | 91,486 | 256 | 37 | 98 | 0.41 |
| 12 | 37 | 95,772 | 269 | 39 | 103 | 0.71 |
| 13 | 37 | 95,154 | 278 | 39 | 104 | 0.43 |
| 14 | 35 | 86,415 | 258 | 37 | 98 | 0.41 |
| 15 | 37 | 114,227 | 277 | 39 | 104 | 0.47 |
| 16 | 37 | 93,091 | 278 | 39 | 104 | 0.47 |
| 17 | 37 | 108,565 | 278 | 39 | 104 | 0.40 |
| 18 | 35 | 104,168 | 257 | 37 | 98 | 0.45 |
| 19 | 38 | 118,524 | 288 | 40 | 107 | 0.45 |
| 20 | 35 | 104,022 | 258 | 37 | 98 | 0.45 |
| 21 | 37 | 84,258 | 277 | 39 | 104 | 0.41 |

Writes are always the uploaded blocks plus the version and head records.
Reads (the client reading the changed directories, the server checking the
new blocks, the Kubo batch rereading them) stay between 98 and 149 for a
repository of 10,000 files. Reading the working directory and hashing it
locally adds about 0.1 s per version.

Disk use:

| When | Block store | Index | Kubo repo |
| --- | --- | --- | --- |
| After version 1 | 199.9 MiB | 11.6 MiB | 203.9 MiB |
| After version 21 | 202.8 MiB | 11.6 MiB | 206.9 MiB |
| End (with the private copy) | 403.3 MiB | | 407.3 MiB |

Twenty versions add 2.9 MiB to the block store. The index is about 1 KiB
per block (held rows and check stats). Nothing was optimized beyond
removing work that grows with the repository.

## Browser bundle sizes

Bytes as served, then gzip -9. Before is the commit this session started
from; after is now.

| Asset | Before | After |
| --- | --- | --- |
| `kunai_wasm_bg.wasm` (every page) | 1,502,243 (278,367) | 1,825,843 (388,762) |
| `kunai_wasm.js` | 37,023 (5,386) | 44,496 (6,549) |
| `kunai.js` | 19,208 (5,825) | 22,983 (6,944) |
| `app.js` | 20,917 (6,672) | 27,869 (8,884) |
| `kunai_render_wasm_bg.wasm` (decrypting pages only) | 1,326,966 (403,484) | unchanged |
| `editor.js` (editor only) | 290,462 (94,041) | unchanged |

The core module grew by 110 KB gzipped: tree reading and checking, git IDs,
and the Unicode normalization tables that name checks need (D96). It was
not trimmed this session.

## Stubbed or incomplete

- Out of scope, as asked: git import and export, CAR streams, batch
  publishing of versions, branches, merges, forks, pull requests, a
  multi-file editor, visual design, profiles. `origin`, `parents` and
  `gitlink` are reserved in the records and refused by instances.
- Repositories are published from the CLI only. The web shows them, with
  no upload or edit; the owner's actions on a repository page are remove
  and (private) replace share link.
- The CLI's directory code uses Unix file APIs (modes, symlinks). The CLI
  no longer builds for Windows; nobody has tried it there.
- A private repository's title is sealed and not shown on its page
  ("Untitled repository"); names and files are.
- Public repository pages do not read files over 1 MiB in the browser: the
  panel checks their entry, and the download comes from the server's raw
  route unverified. `kunai get` verifies them.
- Ranges: one range per request; at most 16 MiB per answer (D90).
- A bundle or a large raw file that fails a check mid-stream can only end
  the stream with an error: the 200 status is already sent (D92).
- `reindex` leaves `files` and `bytes` of repository versions empty and
  does not rebuild check stats (D87); usage and limits are rebuilt.
- Claims and unclaims are in the CLI only; /me shows the plan and usage.
- No payment code; plans are assigned by the operator (`kunai-server plan set`).
- `scripts/browser-test.sh` with no argument runs every browser test against
  one server and trips the per-address write limit (429); verify.sh runs
  each against its own server.

## Verified only offline

- Kubo: batched `block/put`, recursive root pins, `pin/update`, removal of
  blocks freed by an unpin, `resync-kubo` with trees. Against an offline
  node only; providing to the DHT with the `pinned` strategy (D81) at
  10,000+ blocks per version has not been seen on the network.
- The block store is the local disk; R2 and S3 were not used. Timings are
  for loopback HTTP on one machine: real uploads add network latency per
  staging request (four in parallel).
- Caching of the new routes is checked by their headers; Cloudflare was
  not involved.
- The browser checks ran in headless Chromium only.
- IPNS records of repository pins were stored and served locally, never
  published to the network.

## Departures and choices (see DECISIONS.md)

- Schema 1 amended in place, test vectors regenerated (as instructed); the
  schema 0 and 1 index fixtures are retired, and migration is tested from a
  real schema 2 index (D73, D78).
- Version records gain `tree`, `origin`, `parents`; metadata gains `git`;
  each version is a git commit with a synthesized author (D72).
- Names: NFC only, case-insensitive uniqueness, `.git` refused (D74).
- Private repositories seal entries, files and chunks with a deterministic
  nonce per epoch; links stay in the clear so the instance can count
  blocks (D75).
- Per-version reference rows replaced by per-pin held counts (D78); the
  staged upload (D79); a GC queue in bounded steps (D80); Kubo pins and the
  provide strategy kept at `pinned` (D81); what the publish check reads
  (D82); plans, enforcement, accounts and claims (D83 to D85); deny and
  reindex with trees (D86, D87).
- Path URLs (D88). The server never reads a private repository, even with
  `?k=`; single-file pins keep server-side decryption (D89). Text is a
  one-block UTF-8 file: a UTF-8 file over 1 MiB is served as a binary
  attachment (D90). The `/raw` of a fixed single-file version stays
  immutable, although it is not a block-by-CID route (D91). Bundles,
  directory reading, updates by git ID, `get -o`, browser verification
  (D92 to D96).
- A gate filter in verify.sh (`migrates_an_index`) matched no test after
  D73 retired its fixtures, so it passed while running nothing. It now
  names `migrates_a_schema_2_index`.

## What you need to do by hand

- Review this session; the next one starts after the review.
- Decide the plans for kunai.io and write the plans file (docs/plans.md);
  assign plans with `kunai-server plan set <account> <plan>`.
- On a networked Kubo, watch providing with the `pinned` strategy at
  repository scale, and switch to `roots` if it falls behind (D81).
- Run `scripts/scale-test.sh` on the production hardware with R2 to get
  real timings and disk use.
- Decide whether the CLI must build for Windows.
- Everything under "What you need to do by hand" for iteration 1 below
  still applies.
