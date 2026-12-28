# Kunai iteration 2, session 8: one block store

kunai's own block store is now the only copy of content, small or large. Every block has an
HTTPS address made from its hash, on the server or on a public address of the store itself, and
everyone who holds a key reads blocks there and decrypts at home. Kubo keeps no content: it
announces where it is. Files of 64 GiB fit, are never held whole, and an upload that was cut goes on where
it stopped. Milestones A to F are built, on branch `claude/one-block-store-v2`. No record format
changed. The store's object names did: a store or an index made by an earlier kunai is refused by name.
Choices are D200 to D226 in [DECISIONS.md](../../../DECISIONS.md); the design and the research are in
[SPEC.md](../../../SPEC.md) under "The block store" to "Kubo follows".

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

`scripts/verify.sh s8` runs only this session's gate. It needs Docker, and Go for IPFS's conformance tests.
On a machine where kunai already runs, set `KUNAI_IMAGE` to another name first, so that the Compose test
does not replace your `kunai:local` image, and `KUNAI_KUBO_CONTAINER`, `KUNAI_KUBO_RPC_PORT` and
`KUNAI_KUBO_GW_PORT` for the test Kubo.

**Result:** `verify all: passed`, on commit `b68a435`, the last one with code (17 minutes, 478 checks, none
skipped), on a Mac. Three earlier runs stopped at a failure, and the later gates, run one by one, showed more. Three were this
session's: a gate that named a test milestone B had removed, a wrong argument in the new gate, and a test that
expected every file in memory. The others were scripts that only ran on Linux or only on the default ports.

## What the research found

**Question:** can an operator make blocks behind an HTTPS address findable on the public IPFS network
today, without a node that stores them? **Yes, nearly: with a node that stores three small blocks a version.**

- Released Kubo fetches blocks over HTTPS from providers that announce such an address, by default since 0.36.
- `Addresses.AppendAnnounce` lets kunai's Kubo announce the block address as its own. That is a stock setting.
- Kubo refuses to announce a block it does not hold. So it holds, and announces, the version record, the
  head record and the root tree. A client that has found one of them asks the same address for what is beneath,
  so announcing every block is not needed.
- The other ways do not work today with released software: IPNI needs a publisher that no Kubo
  has; no public router was found that takes announcements from everybody; an HTTP server cannot put itself into the DHT.
- **Bitswap must be off on kunai's Kubo.** With it on, a stranger that was already connected asked over
  Bitswap for blocks that are not there and never tried HTTPS.

**A stranger's node can** resolve a pin's name and fetch every block of it over HTTPS, checked by hash.
**It cannot** find a lone inner block by its CID, and a client that speaks only Bitswap (Kubo before 0.36)
gets nothing. All it ever gets is ciphertext and signatures. The table of routes, with links, is in SPEC.md,
"Finding a pin on the IPFS network".

## Each requirement, and what shows it

`gateway`, `kubo_queue`, `repos`, `transfer` are test files of `kunai-server`; `direct`, `big` of `kunai-cli`.

| Requirement | Shown by |
| --- | --- |
| **A.** Blocks by CID as the trustless gateway specification says, CAR of a block, caching, nosniff | `gateway`: `a_block_by_its_hash` |
| IPFS's conformance tests | `scripts/gateway-conformance.sh`: the server passes **12 of the 12** that apply; MinIO's own address, with nothing in front, **9 of 12** (it misses the file name asked for with `?filename=`, twice, and the `X-Ipfs-Roots` header) |
| The store's own address answers the same requests | the same script; `direct`: `blocks_come_from_the_block_address` |
| Nothing but blocks and signed records is reachable there | `kunai-server check-block-url`; `gateway`: `the_block_address_can_be_checked` |
| Tests against an S3 store as well as the local one | gate `s8`: the server and CLI suites run with MinIO |
| Removal deletes from the store, then purges, before the answer | `gateway`: `removed_blocks_leave_the_store_before_the_purge`; `repos`: `a_large_pin_is_gone_when_its_unpin_answers` |
| **B.** A stock node, told only a pin's name, fetches all of it | `scripts/stranger.sh`, with Kubo 0.41.0 and 0.43.2 as the stranger |
| Kubo's disk does not grow with content | `kubo_queue`: `kubo_stores_no_content` (0.7 MB for 67 MB published) |
| The queue survives a kill at any step | `kubo_queue`: `a_kill_at_any_step_loses_nothing` |
| **C.** The server sends records only during a `kunai get` | `direct`: `blocks_come_from_the_block_address`; `s8-blocks` in the browser |
| A range fetches only its blocks | `direct`: `a_range_reads_only_its_blocks` |
| A block that does not match its hash is refused on every path | `direct`: `a_block_that_does_not_match_is_refused`; `s8-blocks` |
| Large files behind a link: 413 and the command; ranges | `direct`: `a_large_file_behind_a_link_is_read_with_the_cli` |
| **D.** 64 GiB, no block over 1 MiB | `big`: `a_file_of_64_gib_has_small_blocks_only` (a made-up tree with real lists, not 64 GiB of data). The format already allowed it |
| No whole file in memory | `big`: `a_large_file_is_never_held_whole`, `git_moves_a_large_file_in_pieces`: 192 MiB file, limit 160 MiB |
| An upload that was killed goes on | `big`: `an_upload_goes_on_where_it_was_cut`; `scripts/big-load.sh` |
| The app shows a name, a size and the command | `s8-blocks` |
| **E.** Refused from the declared size, before the bytes | `transfer`: `a_declared_size_over_the_plan_is_refused_before_the_bytes` |
| And as bytes arrive | `transfer`: `what_a_pin_has_no_room_for_is_not_staged` |
| The example tier; free and pro unchanged | `transfer`: `the_example_plans_file`; [deploy/plans.example.toml](../../../deploy/plans.example.toml) |

## Measured

On a 14-core Mac with other work running, client and server on one machine. Everything is in
[docs/performance.md](../../../docs/history/performance-sessions-3-to-8.md#one-block-store).

| Target | Result | |
| --- | --- | --- |
| Medium repository: every operation within 10% of session 6 | from 7% faster to 2% slower; both versions measured in turns on this machine | **met** |
| Server sends under 1% of the file for a `kunai get` | 397 bytes of 5 GiB | **met** |
| Server memory flat, under 512 MB | 202 MiB at most with 5 GiB, 168 MiB with 0.5 GiB | **met** |
| Server disk grows under 1% of the file | 0.23% | **met** |
| A resumed upload sends again under 1% of what was stored | 0.04% | **met** |
| 1 MiB at a random offset in under 1 s | slowest of 30: 0.06 s | **met** |
| A 20 GiB file | **not run**: it needs 60 GiB, and 43 GB were free | not measured |

- 5 GiB through MinIO: up at 126 MiB/s, down at 251 MiB/s. **MinIO in Docker is the limit in both
  directions:** without kunai it took 135 and gave 251 MiB/s.
- With a local store the server took 749 MiB/s, and a download was limited by one core of the client.
- Disk for the medium repository after all operations: 479 MB, 954 MB before.
- **A first publish of many small files into MinIO is slow:** 11.8 s against 3.9 s into a local store, because each of
  18,700 files is its own request. Real R2 is further away. Small blocks in packs would fix it; not built.

**Is sending blocks straight to the store worth building? Not for speed, and not yet.** The server
spends about 3 s of CPU per GiB and passes on some six times what a 1 Gbit/s link carries. It costs the server's bandwidth,
each byte once in and once out. It starts to pay when the server's link is full or its traffic is billed.
The price: the server would no longer see blocks before they are stored, so it would have to
read them back or trust the store's checksum before a publish.

## Removed or simplified

Recursive pins and `pin/update`, garbage collections in Kubo with their schedule, `kunai-server collect` and
`restore-store`, `kubo_withheld`, `kubo_gc` in `/healthz`, and `KUNAI_DENY_PURGE` (a takedown always deletes).
The queue stays, with three kinds of work: put, drop and IPNS. **The block store now needs a backup of its own:**
Kubo is no second copy any more.

## What did not work as the instructions assumed

- **"Kubo stores no content" has an exception by design:** a pin's root tree (names, sealed) and its records.
- **"At once" for a very large removal.** An unpin deletes for up to 20 s before it answers and leaves any rest to
  the background; the server refuses those blocks meanwhile, a public address of the store does not. 5 GiB
  took 0.5 s.
- **MinIO's images are gone** from Docker Hub and quay.io. The tests use Chainguard's build, pinned by digest.
- **R2 has no bucket policy.** Without the CDN rule in docs/self-hosting.md, `removed/<pin>/<n>`
  would be readable by name: pin IDs and version numbers, no content.
- **git hands out a blob only from its start,** so a push of large files needs that much free disk for a temporary copy.
- **Re-keying a large file reads it twice** at the source.
- **A size declared by an old or changed client may be missing or untrue.** Totals are checked again as bytes
  arrive; the size of one file inside ciphertext is known only at the publish.

## Tests changed, and tests not seen failing

- `unpinned_version_leaves_kubo` is gone: it tested that content leaves Kubo, where it never is now. `kubo_queue` checks the records.
- `plans_limits_and_downgrade` stages less: its large file is now refused before it is stored, and the test says so.
- The core of milestone A to F was seen failing first. Not seen failing: `uploads_finish_with_little_memory` was made
  stricter after the code, and the checks inside `big-load.sh` and `stranger.sh` were written with what they measure.

## Bugs found on the way

- A reader that met a publish got a 404 for the head that had just been replaced (also in session 7's code). It asks again now.
- `kunai unshare` refused IDs that start with `-`.
- A block that the store failed to delete was forgotten. It stays queued now.
- 64 uploads at once could hold 1 GiB of server memory. They share 192 MiB now.
- `reindex` gave up on every pin at the first missing record.
- `s5-screens`, `s5-memory`, `m6-e2e.sh`, `many-pins.sh`, gate 2 and the scale test did not run on a Mac or beside a running
  kunai. They do now. `many-pins.sh` also counts blocks, which no longer come from `/api/`; its targets are still met.

## Stubbed or incomplete

- `kunai publish <file>` of a large or binary file makes a folder with that one file; there is no pin of a bare large file.
- The server's batches without a stream (`POST /api/v1/stage`, 16 MiB each) are bounded by connections, not by the shared memory.
- A purge that fails is logged and not retried.
- `cargo clippy -D warnings` is still no gate.

## Verified only offline

- **No public IPFS network, R2 or CDN.** The stranger's node ran on a closed Docker network with its own DHT and a
  test certificate, which it was told to accept; nothing else about it was changed.
- The Cloudflare and R2 instructions are written from their documentation.
- Speeds are loopback speeds. A real network adds its round trips.

## What must be checked on a public server

To prove that a stranger's IPFS node can find and fetch a pin:

1. `KUNAI_BLOCK_URL` is an `https` name with a public certificate and HTTP/2: `kunai-server check-block-url` exits 0.
2. `curl -I "https://<blocks>/ipfs/bafkqaaa?format=raw"` answers 200 with no redirect.
3. `removed/…`, a listing of the bucket and any other path answer 403 or 404 from outside.
4. In kunai's Kubo, `ipfs id` lists `/dns/<blocks>/tcp/443/https`, and port 4001 can be reached from outside.
5. From another network, with an unchanged Kubo 0.36 or newer that never met yours: `ipfs name resolve <pin id>`.
6. There, `ipfs routing findprovs <root CID>` names your peer ID **with** the `https` address.
7. There, `ipfs refs -r <version CID>` fetches everything; your Kubo's `ipfs bitswap stat` still says 0 blocks sent, and your CDN's log shows the requests.
8. The same after a day (records are announced again) and after an update of the pin.
9. After `kunai unpin`: the block URLs answer 404 at the CDN too, not from its cache.
10. `scripts/exit-test.sh` and `scripts/ipns-measure.sh`, still not run, for IPNS over public gateways.

## What this says about the things not started

- **Deployment, real R2, a real CDN.** Everything needed is configuration. The points above are open, and the time R2
  takes for many small objects.
- **Compression or smarter chunking.** Blocks are ciphertext, so both must happen before sealing. The chunk list has
  one exact shape per size and the server checks it: chunks of varying size need a new schema number. Weights barely compress.
- **Uploads straight to the store.** See above. `have`, resuming and the exact list of blocks per stream already fit it.
- **Publishing a key openly.** The block address serves ciphertext to anybody, so a published key opens the pin for
  everybody with no server involved, and CDN copies of removed blocks would stay readable until purged.
- **Branches, merges or tags.** Nothing here helps or hinders. Several heads mean several roots to announce.
- **Big-file upload in the browser.** The server's side is ready: streams, `have` and the declared size. The browser would have
  to read the file twice, as the CLI does, and hash it in a worker.

## What you need to do by hand

- **Your running local instance:** its data is of an older kind, which this code refuses by name. Do not
  point the new image at that volume. I left the containers `kunai-kunai-1` and `kunai-kubo-1` alone.
- **Delete the remote branch `claude/one-block-store`.** By my mistake its first commit has 3,809 build files (about
  290 MB). They hold local paths and, as far as I know, no secret. The work is on `claude/one-block-store-v2`, without them.
- **Your branch `claude/local-ui-and-setup` is not in this one,** and its decisions are numbered D193 and D194. From
  it I copied only what makes the scripts run on a Mac (`scripts/{m3-e2e,m6-e2e,m7-compose,scan-corpus}.sh`,
  `crates/kunai-cli/tests/git.rs`). Expect small conflicts there and in `scripts/bench/many-pins.cjs`.
- Set the numbers in `deploy/plans.example.toml`; they are placeholders. For large files also raise
  `KUNAI_RATE_IP_UPLOAD_BURST` and `_PER_HOUR`.
