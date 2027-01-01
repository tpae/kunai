# HTTP API

Every address of an instance, its errors and its limits. What the records hold is in [protocol.md](protocol.md). To read a share link, [agents.md](agents.md) is enough.

## Addresses

Writes are authenticated by the signed records themselves, so the API has no sessions or tokens. An account is a key too (see [Plans and accounts](architecture.md#plans-and-accounts)).

| Method and path | Purpose |
| --- | --- |
| `POST /api/v1/publish` | Create a pin or add a version |
| `POST /api/v1/publish/batch` | Any number of versions and the moves of names, in one commit |
| `POST /api/v1/prune` | Remove versions that no name reaches |
| `POST /api/v1/grants` | Create a share link's grant |
| `POST /api/v1/grants/list` | A pin's grants, for its owner |
| `POST /api/v1/grants/revoke` | Delete a grant |
| `GET /api/v1/grants/<lookup ID>` | The signed grant with its wrapped key, for clients that open a link locally |
| `GET /api/v1/grants/<lookup ID>/after/<seq>` | Hold until the pin's record is newer than `seq` (see [Following a link](protocol.md#following-a-link)) |
| `POST /api/v1/unpin` | Remove one version or a whole pin |
| `POST /api/v1/have` | Which of these blocks a pin holds or has staged |
| `POST /api/v1/stage` | Stage a batch of blocks for a pin's next repository version |
| `POST /api/v1/stage/car` | Stage many blocks from one CAR stream |
| `POST /api/v1/claim` | Link a pin to an account, or unlink it |
| `POST /api/v1/aside` | Give the instance blocks of a pin that no version leads to: a `StageBody` with the signed command `aside`. They hold proofs, which the instance is not told. They count as the pin's bytes, at most 16,000 of them |
| `POST /api/v1/proofs/stamp` | Have a version stamped: the signed command `stamp`, whose target is the version. 201, or 200 when it has a proof (see [Timestamps](protocol.md#timestamps)) |
| `POST /api/v1/proofs` | Upload a proof: `ProofBody {schema, command, version, proof}`. The command is `proof`, and its target the hash of the version and the proof's own CID |
| `POST /api/v1/proofs/get` | The proof file of one version: the signed command `proof-get`, whose target is the version |
| `POST /api/v1/proofs/list` | JSON: what the instance holds of a pin's proofs, `{pin, proofs: {<version CID>: {state, block, time}}}`. The signed command `proofs` |
| `GET /api/v1/grants/<lookup ID>/proof/<version CID>` | The proof file of a version that the link shows |
| `GET /api/v1/proofs/<anything>` | 404 `no_proof`, always the same |
| `POST /api/v1/reports` | Report a share link: JSON `{link, reason}`. `/report` is the same as a form |
| `POST /api/v1/usage` | A pin's or account's plan, limits and usage |
| `GET /s/<token>` and below | Read through a share link (see [Share links](protocol.md#share-links)) |
| `GET /agents.txt`, `/agents/skill.md` | How an agent reads and follows a link here |
| `GET /llms.txt` | What there is to read on this instance, for a program that knows its address alone. `/` answers the same to `Accept: text/markdown` |
| `GET /welcome`, `/cli`, `/about` | The guides, as a page, or as markdown to `Accept: text/markdown` and at `/welcome.md`, `/cli.md`, `/about.md` |
| `GET /robots.txt`, `/sitemap.xml`, `/favicon.ico` | For search engines and browsers. The map has the public pages alone. robots.txt closes `/s/` to crawlers, and not to named fetchers that open one link for a person |
| `GET /p/<pin id>`, `/v/<version CID>` and below | That the pin is private; the owner's page in a browser |
| `GET /api/v1/car/<version CID>` | One version's record, trees and blocks as a CAR stream of ciphertext (see [One-stream fetch](#one-stream-fetch)) |
| `POST /api/v1/blocks` | Up to 256 blocks in one answer (see [Several blocks in one request](#several-blocks-in-one-request)) |
| `POST /api/v1/car` | The same for up to 256 versions of a history, each block once (see [Many versions in one stream](#many-versions-in-one-stream)) |
| `GET /api/v1/pins/<pin id>` | JSON: head and version list |
| `GET /ipfs/<cid>` | Raw block bytes, ciphertext or signed records (see [The block address](architecture.md#the-block-address)) |
| `GET /ipns/<pin id>` | The signed IPNS record |
| `GET /api/v1/ipns/<pin id>` | The same, never from a cache |
| `GET` and `PUT /api/v1/keychain` | Fetch or store the passkey-encrypted keychain |
| `POST /api/v1/passkeys`, `/passkeys/add`, `/passkeys/remove` | One signed command of the account key: list its passkeys, tie one to it (with the passkey's own signature in the headers of `GET /keychain`), or delete one's keychain |
| `GET /healthz` | `{"up": …, "accepting_pins": …}` and nothing more. 200 while kunai can serve and accept writes, 503 when the block store does not answer or the index takes no writes. The operator's address (`KUNAI_OPERATOR_BIND`) answers the same path in detail: see [self-hosting.md](self-hosting.md) |

**Publish**

The body carries the signed version record, the signed head record, the signed IPNS record and, for a single-file version, the content block. A repository version carries no content: its blocks were staged (see [Uploading a repository](protocol.md#uploading-a-repository)). The server then:

1. Recomputes every CID and rejects any mismatch.
2. Verifies every signature against the pin key.
3. Checks the numbers, the parents and that the head replaces the current one (see [Moving names](protocol.md#moving-names)). For a schema 2 head: that `n` is the current head plus one and that `prev` is the current head.
4. Applies the size cap, rate limits, and denylist.
5. Checks a repository's tree from its root (only blocks the pin does not hold yet), then the plan's limits.
6. Writes the blocks to the block store and, in one index transaction, records the version and queues what Kubo has to do: put and pin the records and the root tree, drop the old head, put the IPNS record. No request waits for Kubo.
7. Updates the index and returns the pin ID and version CID.

Posting the same records twice is a no-op. A stale `replaces` or `prev` returns a conflict with the current head, so the client can rebase.

**Batch publish**

`BatchBody {schema, versions, head, ipns}` in strict DAG-CBOR, where each of `versions` is `{content, version}`: the version records oldest first (with the content block of a single-file version), one head record and one IPNS record for the last of them. The checks are those of a publish, for every version: signature, shape, tree, plan. With a schema 3 head the versions form a graph and there may be none at all; the pin need not exist. With a schema 2 head they must be a line on top of the current one. The head's `seq` need only be higher than the current one, and one batch raises it by one. All versions are committed in one database transaction: all are published or none is. At most `KUNAI_MAX_BATCH_VERSIONS` versions (default 1,000) and 16 MiB. A batch takes one token from the rate limits, as one publish does; the bytes it adds count in full.

**Errors**

Under `/s/` and `/api/` an error is one line of text, `<code>: <sentence>`. With `Accept: application/json` it is `{"error": "<code>", "message": "<sentence>"}`; some have `current` or `work` beside these. A client whose `User-Agent` is `kunai-cli/…` or `git-remote-kunai/…` gets JSON too, since releases from before there was a choice expect it. The `Kunai-Error` header has the code, also on a `HEAD` and on a page. A browser that opens a link gets a page. Codes do not change; sentences may.

| Code | Status | When |
| --- | --- | --- |
| `link` | 404 | The link never existed, ended, was revoked, or opens nothing any more: one answer for all |
| `version_not_found` | 404 | The link works and shows no version of that number |
| `not_found` | 404 | No such path in the version, or no such address, pin or block |
| `no_proof` | 404 | The version has no timestamp |
| `proof_invalid` | 400 | A proof is cut short, over a limit, or has a step that kunai does not take |
| `proof_other_version` | 400 | A proof is for another version |
| `proof_calendar` | 400 | A proof names a calendar that is not on the instance's list |
| `proof_mismatch` | 400 | A proof does not lead to the block it names |
| `headers_disagree` | 502 | Two sources give different headers for a block |
| `headers_missing` | 502 | Fewer than two sources gave a block's header |
| `calendars_unavailable` | 502 | No calendar answered, so nothing was stamped |
| `stamping_off` | 501 | The instance asks no calendars |
| `never_changes` | 409 | A wait on a link that shows one version |
| `too_many_waits` | 429 | A cap on held requests |
| `rate_limited` | 429 | Too many requests or writes |
| `byte_budget` | 429 | Too many bytes written from the address or to the pin |
| `upload_budget` | 429 | Too many bytes uploaded |
| `unclaimed_limit` | 429 | The day's new pins or bytes without an account, per address |
| `new_accounts` | 429 | The day's new accounts, per address |
| `removed` | 410 | Removed by its author |
| `removed_by_instance` | 410 | Removed by the instance |
| `denied` | 451 | On the instance's denylist |
| `bad_request` | 400 | The request is not well formed |
| `invalid` | 400 | A record breaks a rule |
| `needs_newer_kunai` | 400 | A record needs something that this kunai does not know (its `crit`): update it |
| `signature` | 400 | A signature does not hold |
| `not_one_signature` | 400 | A record of schema 4 has another number of signatures than one, or one of another kind |
| `hash` | 400 | Bytes do not have the hash they are named by |
| `missing_block` | 400 | A version names a block that was not staged |
| `key` | 403 | A key does not open what it should |
| `plan_limit` | 403 | Over a limit of the plan; `current` says which |
| `account_required` | 403 | The instance takes pins of accounts only |
| `blocked` | 403 | The key may not publish here |
| `unauthorized` | 401 | A keychain request without the passkey's signature |
| `conflict` | 409 | The pin has moved on; `current` is its head |
| `too_large` | 413 | The request, or what a link would read out, is too large |
| `length_required` | 411 | An upload without its length |
| `encoding` | 415 | A content encoding the server does not take |
| `range` | 416 | The file has no such bytes |
| `method_not_allowed` | 405 | The address does not take the method |
| `timeout` | 408 | The request took too long |
| `work_required` | 428 | See Proof of work |
| `busy` | 503 | Too many streams or uploads at once |
| `store_unavailable` | 503 | The block store does not answer |
| `reports_full` | 503 | The queue of reports is full |
| `unclaimed_full` | 507 | No room for pins without an account |
| `instance_full` | 507 | No room for new pins |
| `internal` | 500 | The server's fault |

**Rate limits**

Every `429` answer carries `Retry-After`: the seconds until the bucket that refused the request holds enough for it (at least 1). The CLI and the git helper wait that long and send the request again, for up to `KUNAI_WAIT` seconds per request (default 900; `KUNAI_PUSH_WAIT` for the writes of a git push), and fail at once when the wait would be longer.

**Proof of work**

An instance may ask for it (`KUNAI_WORK_BITS`, off by default) before it takes a publish or staged blocks for a pin without an account, or the first pin of a new account. It answers `428` with `{"error": "work_required", "work": {"challenge", "bits"}}`. The client finds a number `n` for which `SHA-256(SHA-256(challenge) || n as 8 bytes, little-endian)` begins with `bits` zero bits, and sends the request again with `Kunai-Work: <challenge>.<n>`, `n` in decimal. The challenge names the pin and a time an hour ahead; the answer holds for that pin until then. To a client it is opaque up to the first dot, which ends the pin's ID. Clients refuse more than 26 bits. No record has anything of it.

**A store that is away**

A request that needs the block store while that does not answer gets `503` with `{"error": "store_unavailable"}` and `Retry-After`, within `KUNAI_STORE_TIMEOUT_SECS`.

**Signed commands**

Unpin, unshare, listing grants, staging, `have` and usage carry a small signed `Command {schema, op, origin, pin, target, ts, sig}`. The server accepts it only if the pin key signed it, the origin is its own, and the timestamp is within five minutes. The server rejects any head record whose `seq` is not higher than the current one.

**Raw responses**

The body is the exact content bytes. Provenance goes in headers, so nothing is mixed into the text.

| Header | Value |
| --- | --- |
| `Kunai-Pin` | Pin ID |
| `Kunai-Version` | Version record CID |
| `Kunai-Number` | Version number, and whether it is the latest |
| `Kunai-Labels` | Empty. Reserved for moderation labels |
| `Kunai-Timestamp` | On answers to a link: `none`, `pending`, or `complete; block=<height>; time=<Unix seconds>`. The instance's word, until `kunai proof` checks it |
| `ETag` | The version and the form of the answer (see [Following a link](protocol.md#following-a-link)) |
| `Kunai-Changes` | `never`, on an answer that shows one fixed version |

**Caching and privacy rules**

- A block (`/ipfs/<cid>`) never changes and is ciphertext: it is served as immutable, and purged from the edge when removed.
- An answer that holds decrypted content is `no-store`, everywhere. So is every answer to a link request or a grant request, whatever its status.
- The access log has, for each request, the method, the route's pattern, the status and the time. Never the path, on any route: a link pasted into the wrong address would be in it. A request that matches no route is logged as `(no route)`. Query strings are never logged. Libraries log at `info` at most, whatever `RUST_LOG` says, because below that they write out what they parse. Every response sends `Referrer-Policy: no-referrer`.
- A reverse proxy in front has its own log. [self-hosting.md](self-hosting.md) says how to keep `/s/` paths out of it. The shipped Compose file has no proxy.

## One-stream fetch

`GET /api/v1/car/<version CID>` streams one version as a CARv1 (`application/vnd.ipld.car; version=1; order=unk; dups=n`), for single files and repositories alike. Its one root is the version record. The blocks are the record, then the tree blocks and chunk lists from the root down, then the file blocks: each block once, each after a block that links to it. The stream never follows `prev`. What is sent is what is stored: ciphertext. The client decrypts.

- **Only what is missing.** `?have=<version CID>` names a version of the same pin whose files the client has. Blocks of that version are left out. The server finds the difference by walking both trees side by side and stopping where they are equal, so its work follows the difference. For a changed file of several chunks every chunk is sent, since a client keeps files and not blocks. A `have` that is not a version of this pin is 404; one that was removed leaves nothing out.
- **Compression.** None: ciphertext does not shrink.
- **Rules.** Removed versions (410) and denied pins and versions (451). A denied block inside the tree is left out; asking for it alone gives the 451. `Cache-Control` is `private, no-cache`.
- **Limits.** At most `KUNAI_MAX_STREAMS` streams at once, uploads included (default 64), a quarter of them per address; more get 503 `busy` with `Retry-After`. A client that takes nothing for `KUNAI_STREAM_IDLE_SECS` (default 30) is dropped. Uploads have the same idle limit and `KUNAI_STREAM_TIMEOUT_SECS` (default 1800) in all.
- **Clients** (`kunai get` of a whole version, `git-remote-kunai`) check every block against its CID as it arrives, take only blocks that a block before them links to, and then verify and decrypt as with single requests. A block the streams did not bring (no such endpoint, 503, a stream cut short, a corrupted or denied block) is requested on its own. `KUNAI_TRANSFER=per-block` never uses streams; `KUNAI_TRANSFER=stream` fails where it could not.
- **IPFS gateways.** With a gateway as the source, a whole version comes from `/ipfs/<root>?format=car&dag-scope=all`. It is asked for from the root tree, not the version record, whose `prev` a gateway would follow. A gateway cannot leave out what the client has, so updates from one go block by block.

### Several blocks in one request

`POST /api/v1/blocks` answers with blocks whose hashes the client knows, for a client that walks a tree and learns the hashes of each level from the one above. The body is JSON: `{"cids": ["<cid>", …]}`, 1 to 256 of them; a body that is anything else is 400.

- **What comes.** A CARv1 without roots, with the blocks in the order asked, each once, until 4 MiB are full; the first always comes.
- **What is left out.** What did not fit, and every block that `GET /ipfs/<cid>` would not serve: not here, removed or denied. The client asks for the rest in another request, and when an answer brings none of them, for each on its own, which says why.
- **It is a read.** It does not count as a write, and `Cache-Control` is `no-store`: a cache in between cannot use it. A block asked for on its own is cacheable for ever, as before.
- **Clients** use it for two or more blocks, and only while the server itself is the block address. Where the instance names another one (`KUNAI_BLOCK_URL`), they go on asking there, block by block: those requests never reach the server, and must not begin to.
- **What the server learns.** Which hashes one client asks for together. It learned the same from requests one by one, which came from one address within the same moment.

### Many versions in one stream

`POST /api/v1/car` streams many versions of a history in one answer of the same form, for a clone or a fetch of more than one version. The body is JSON: `{"versions": [["<version CID>", "<have CID>", …], …], "send": "all"}`.

- **What comes.** For each version in the order asked: its record, then its tree blocks and file blocks that none of the `have` versions named with it holds. A `have` is normally a parent, which the client has or asks for too. Each block comes once in the whole answer. The roots of the CAR are the version records.
- **`send`.** `all` (the default), `tops` (each record and its root block) or `records` (the records alone). A walk through a history uses the last two.
- **What is left out.** A version that is not here, was removed or is denied, and a denied block: the client asks for those on their own and is told why. A `have` of another pin than its version, or one that is not here, leaves nothing out.
- **Limits.** 1 to 256 versions and at most 4,096 CIDs in all; a body that is anything else is 400. It takes one of the `KUNAI_MAX_STREAMS`, and the idle limit is the same. It is a read: it does not count as a write. `Cache-Control: no-store`.
- **What the server learns.** That one client reads these versions, which the requests one by one said too. It is given no name of a branch or a tag.
- **Clients.** `git-remote-kunai` asks for 64 versions a stream, four streams at a time, and begins while it is still walking the history. It reads the walk's records ahead in the same way, up to 2,048 versions. Each block is checked as before. When it gets no stream for such a request, as from an older instance, it uses one stream per version, and without that, single blocks.

## Serving content

This is what [Reading through the server](protocol.md#reading-through-the-server) serves. A path is resolved from the version's root tree on every request; each directory on it is checked as in [Verifying a path](protocol.md#verifying-a-path). A path that does not exist is 404.

| Request | Answer |
| --- | --- |
| A directory, plain or `/raw` | One line per entry, `<kind>\t<size>\t<name>`, `/` after a directory's name. Kinds: `file`, `exec`, `dir`, `symlink`, `gitlink`. A name with a control character, `"` or `\` is quoted with C escapes, as git does |
| `/ls[/<path>]` | `{pin, version, n, root, path, kind, entries}` for a directory, `{…, kind, entry, raw}` for a file. An entry is `{name, kind, size, cid, git}` (`git` in hex) |
| `/bundle` | `application/x-tar` attachment: every file, directory and symlink under `<name>-v<n>/`, file modes 644 or 755, the version's `created` as mtime. GNU long-name entries for paths over 100 bytes. Streamed; every block is checked as it is read, and a failure ends the stream with an error |

**Content types.** A file is text when it is one block (kind `file`) or a symlink target, and its bytes are UTF-8 without NUL. Text is `text/plain; charset=utf-8`. Everything else is `application/octet-stream` with `Content-Disposition: attachment` and the file's name. No user byte is ever served as HTML, SVG, script or style; every response also carries `nosniff` and a CSP of `default-src 'none'` (plus the page's own scripts on pages).

**Ranges.** Raw files take one `Range: bytes=` range (`a-b`, `a-`, `-n`) and answer 206 with `Content-Range`, or 416 with `bytes */<size>` when it cannot be satisfied. Several ranges or another unit get the whole file. A range of a large file reads only the chunks it covers; one answer holds at most 16 MiB, and a longer range gets its first 16 MiB (a shorter 206 is allowed; clients ask again). A file of one block is read and checked whole.

**Too large for a link.** A file or a folder's bundle of more than `KUNAI_LINK_MAX_BYTES` (default 1 GiB) is not read out: 413 `too_large`, with the `kunai get` command that reads it. The page of such a file shows its name, its size and that command, and no download.

**Large files.** A raw file of more than one block is streamed one chunk at a time; every chunk is hash-checked and the whole file against its git blob ID. A mismatch ends the stream with an error, so a client never sees a clean end.

**Takedowns.** A denied block is refused on every path (451), so denying one file of a repository holds whatever path names it. Since blocks are sealed per path, denying a block does not touch the same bytes at another path or in another pin.
