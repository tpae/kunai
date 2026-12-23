# Kunai v1 technical spec

Dec 20, 2026 · @Terence

## Summary

Kunai is a paste service where every pin is immutable, signed by its author, and retrievable without kunai. v1 proves that claim end to end with the smallest product that is still pleasant to use.

A pin is a piece of text (markdown, code, agent context) with a link. Publishing a change creates a new version. Nothing is overwritten.

The promises v1 has to keep:

- **It hasn’t changed.** A version link always returns the same bytes, and anyone can check the hash.
- **Edits are visible.** Every version is signed by the pin’s key and linked to the one before it.
- **Links don’t rot.** Content and signatures live on IPFS and can be fetched and verified with no kunai server.
- **Private is private.** Kunai stores only ciphertext for private pins. Plaintext exists in server memory only while serving a link that carries the key.
- **No account.** A pin is owned by a key the user holds. A passkey is optional.

The stance is open, verifiable, and self-hostable, not fully decentralized. The API is the product. IPFS is the storage guarantee underneath it.

## Scope

v1 covers publishing, sharing, versioning, and verified retrieval for humans and agents. Community features wait until the core is proven.

**In v1**

- Editor as the homepage, publish, instant link
- Public and private pins, with the key carried in the link
- New versions with history, a latest link, and permanent version links
- Raw fetch for agents with one `curl`
- A CLI that publishes, fetches, and verifies with a key file
- A verified panel on every pin: signer, hash, history
- “Your pins” from a key in the browser, with optional passkey backup
- Key rotation for private pins
- Size cap, rate limits, denylist, and unpin

**Out of v1**

- Likes, visit counts, profiles, GitHub sign-in
- AI moderation and spam detection
- Search and discovery
- Self-host packaging beyond a Docker Compose file
- An MCP server (the CLI and raw fetch cover agents for now)

**Reserved so later work needs no migration**

- An optional author signature slot on every version record, for profiles
- A schema version field on every signed record

## Architecture

Kunai is one Rust binary next to one Kubo node on a single box, with Cloudflare in front as cache and R2 as the block store.

*Diagram: One box runs the server and Kubo, with Cloudflare in front (architecture · 2 clients, 1 box, 2 backing services)*

Clients only speak HTTPS to Cloudflare. Kubo is the only part that talks to the IPFS network, and anyone can fetch the same blocks from that network without kunai.

This replaces the earlier Worker plus queue plus sidecar idea. Kubo needs a box anyway, so the server runs beside it and talks to Kubo over localhost. That removes two moving parts and makes self-hosting a single Compose file.

**Rust workspace**

| Crate | Role | Targets |
| --- | --- | --- |
| `kunai-core` | CIDs, signed records, encryption, key derivation, IPNS records, link parsing | native, wasm32 |
| `kunai-render` | Markdown and code to sanitized HTML | native, wasm32 |
| `kunai-server` | HTTP API, pages, storage, Kubo client, IPNS republisher, rate limits | native |
| `kunai-cli` | Publish, fetch, verify, history | native |
| `kunai-wasm`, `kunai-render-wasm`, `kunai-pick-wasm` | Thin `wasm-bindgen` wrappers for the browser, loaded when needed: core; render; the `.gitignore` matcher for folders | wasm32 |

One `kunai-core` is used by the server, the CLI, and the browser. Hash and signature parity is then a property of the build, not something three implementations have to agree on.

**Where Rust stops**

- **Editor and passkey calls are JavaScript.** The editor is a plain text area and WebAuthn is a browser API. Everything that touches bytes goes through WASM.
- **Kubo is Go.** Replacing it with a Rust libp2p node is possible later and is not worth the risk in v1.
- **No Rust frontend framework.** Pages are server-rendered HTML. That is lighter than shipping a WASM app.

**Likely crates** (pin versions at build time)

| Need | Crate |
| --- | --- |
| HTTP server | `axum`, `tokio`, `tower` |
| Index database | SQLite through `sqlx` |
| Block store (R2 or local disk) | `object_store` |
| Kubo RPC | `reqwest` |
| Signatures | `ed25519-dalek` |
| Encryption and key derivation | `chacha20poly1305`, `hkdf`, `sha2` |
| CIDs and records | `cid`, `multihash`, `serde_ipld_dagcbor` |
| IPNS records | `rust-ipns`, or a small in-house encoder if it does not build for wasm32 |
| Passkeys, server side | `webauthn-rs` |
| Markdown, sanitizing, highlighting | `pulldown-cmark`, `ammonia`, a lexer of our own |
| HTML templates | `maud` |
| CLI | `clap` |

**Deployment**

- **Box:** 2 vCPU, 2 GB RAM, small SSD. Runs `kunai-server` and Kubo 0.39 or newer.
- **Kubo:** `server` profile, swarm port 4001 open on TCP and UDP, RPC and gateway bound to localhost.
- **R2:** primary block store. Kubo’s local datastore is the second copy, moments behind it (see Kubo follows).
- **Cloudflare:** proxies HTTP to the box and caches immutable responses. It never sees libp2p traffic.

A single box is a single point of failure for writes. Reads of public pins survive an outage through the Cloudflare cache and through IPFS.

## Data model

A pin is content blocks, signed version records, and a signed head record that one IPNS record points to. The database only indexes them.

**Pin**

A pin is identified by the public key of its own Ed25519 keypair. The pin ID is that key encoded as an IPNS name (a `k51...` string). Each pin has its own key, so pins are unlinkable unless the author chooses to sign them with a profile.

A pin holds either a single text (a *single-file pin*, as in iteration 1) or a whole repository (a *repository pin*, see [Repositories](#repositories)). Each version of a repository pin is a snapshot of the whole tree.

**Content block** (single-file pins)

- The exact bytes of the text for a public pin, or the ciphertext for a private pin.
- One raw IPFS block: CIDv1, `raw` codec, sha2-256.
- Capped at 1 MiB, so a single-file version is always one block. Repositories split large files into chunks instead.

**Version record**

A small DAG-CBOR block, deterministically encoded and signed by the pin key. Its CID is the permanent ID of that version.

| Field | Meaning |
| --- | --- |
| `schema` | Record format version, `1` |
| `pin` | Pin public key |
| `n` | Version number, starting at 1 |
| `content` | CID of the content block of a single-file pin, else null |
| `tree` | CID of the root tree block of a repository, else null. Exactly one of `content` and `tree` is set |
| `origin` | Reserved: what version 1 was copied from. Only version 1 may set it. Verifiers accept and ignore it; instances refuse records that set it. Null |
| `parents` | Reserved: further parents of a merge, a non-empty list of distinct version record CIDs not repeating `prev`. Verifiers accept and ignore it; instances refuse records that set it. Null |
| `prev` | CID of the previous version record, or null for the first |
| `created` | Unix time in seconds, set by the author |
| `meta` | Title, media type, language hint, and the version as a git commit (`git`). Public pins only |
| `enc` | Null for public. For private: algorithm, key epoch, and the encrypted `meta` |
| `author` | Optional profile public key and its signature. Unused in v1 |
| `sig` | Ed25519 signature by the pin key over all other fields |

**IPNS record**

A standard IPNS record signed by the pin key. Its value is `/ipfs/<head record CID>`. This is what lets any IPFS client find the latest state without kunai.

**Head record**

A small signed DAG-CBOR block that the IPNS record points to. It holds the CID of the latest version record and, for private pins, the content keys wrapped under the current link key. Publishing a version or revoking a link writes a new head record.

| Field | Meaning |
| --- | --- |
| `schema` | Record format version, `1` |
| `pin` | Pin public key |
| `seq` | Counter that increases with every head record. Also used as the IPNS sequence number |
| `head` | CID of the latest version record |
| `generation` | Link key generation, starting at 0. Private pins only |
| `keys` | Map from epoch to that epoch’s content key, wrapped under the current link key. Private pins only |
| `sig` | Ed25519 signature by the pin key over all other fields |

**What verification means**

Given a pin ID, a client can check everything itself:

1. The IPNS record is signed by the key in the pin ID.
2. It points to a head record, and through it a version record, both signed by the same key.
3. The record’s `content` CID matches the hash of the bytes received; for a repository, every block on the path read is checked from the `tree` root down (see [Verifying a path](#verifying-a-path)).
4. Following `prev` walks the full history, each step signed.
5. `meta.git.id` is the git commit of the version’s files, whose parent is the previous version’s commit. A reader recomputes it whenever it has the data (the whole text, or the root tree and the previous record) and rejects a mismatch.

**Metadata** (`meta`, sealed into `enc.meta` for private pins)

| Field | Meaning |
| --- | --- |
| `title` | Title, or null |
| `mime` | `text/markdown` or `text/plain` for a single file; `inode/directory` for a repository |
| `lang` | Language hint for code, such as `rust`; null for prose and repositories |
| `git` | `{id, author, committer, headers, message}`: `id` is the 20-byte SHA-1 commit ID and always written. The other four are the raw bytes of the commit fields when the version came from git, or all null; then they are synthesized (see [Versions as git commits](#versions-as-git-commits)) |

**Index database**

SQLite holds pins, versions, cached IPNS records, short link aliases, passkey keychains, and the denylist. Pins, versions, and IPNS records can be rebuilt from the blocks. Aliases, keychains, and the denylist are local to an instance and need backups.

## Repositories

A repository pin's version names a root **tree block**. Every directory is one DAG-CBOR tree block (or, when very large, a few; see parts below). Files are raw blocks, chunked over 1 MiB. Everything is content-addressed, so an unchanged file or directory has the same CID in every version and is stored once. There is no cap on the number of files or on total size; the only fixed size is the 1 MiB block.

**Tree block**

| Field | Meaning |
| --- | --- |
| `links` | The children's CIDs, as real IPLD links, always in the clear |
| `entries` | Public pins: one entry per link, in the same order. Private pins: null |
| `sealed` | Private pins: the DAG-CBOR list of entries, sealed under a content key. Public pins: null |

**Entry**

| Field | Meaning |
| --- | --- |
| `name` | One path segment (rules below) |
| `kind` | `file`, `chunked`, `dir`, `symlink`, `gitlink` or `part` |
| `size` | Bytes of a file or symlink target; for `dir` and `part`, the sum of the sizes beneath; 0 for `gitlink` |
| `exec` | The executable bit; only files may set it |
| `git` | The git object ID of the child (blob, tree or commit), 20 bytes; 20 zero bytes for a `part` |
| `epoch` | Private pins: the key epoch the child's blocks are sealed under. Public pins: null |

**Kinds** and the block a link names:

| Kind | Link | Git mode |
| --- | --- | --- |
| `file` | One raw block with the whole file: size at most one chunk | `100644`, or `100755` with `exec` |
| `chunked` | A chunk-list block (dag-cbor) | `100644` / `100755` |
| `dir` | A tree block | `40000` (printed as `040000` by `git ls-tree`) |
| `symlink` | One raw block holding the target: 1 byte to one chunk, no NUL | `120000` |
| `gitlink` | Reserved for submodules: not followed (builders write an identity-multihash raw CID of the commit). Verifiers accept and ignore it; instances refuse it | `160000` |
| `part` | A tree block holding a run of a large directory's entries | none |

**Chunks.** The chunk size is 1 MiB (1,048,576 bytes) for public pins and 1 MiB − 40 bytes for private pins, so that a sealed chunk is still one block. A file of at most one chunk is `file`; a larger one is `chunked`. A chunk-list block is `{chunks: [CID]}`. A list over n ≤ 16384 leaves links the n raw chunks in order; over more, its links are lower chunk lists, each a full subtree of 16384^(h−1) leaves except the last, where h is the least height with 16384^h ≥ n. All chunks are full except the last. The shape follows from the size in the entry, so a reader checks it and finds the chunks of any byte range by arithmetic.

**Names.** A name is 1 to 255 bytes of UTF-8 in Unicode NFC, with no `/` or NUL, and is not `.`, `..` or `.git` in any case. Names in one directory are unique ignoring case (Unicode lowercase). Clients normalize file-system names to NFC before building.

**Entry order (frozen).** Entries are in strictly increasing order of the bytes of their UTF-8 names. Git's own order is applied only when computing a git tree ID.

**Large directories.** A directory whose tree block would exceed 1 MiB is split into `part` entries under an index block (recursively, if the index itself is too large). A block holds only parts or no parts. A part is named by the first name in its block, its size is the sum of its entries, its git ID is zero. Verifiers accept any split whose parts are in order and named by their first entry. Builders split at content-defined points: after a name whose SHA-256 begins with a zero byte and then a byte below 64, or before an entry that would take the part over 768 KiB of encoded entries and links. Adding a name therefore rewrites one or two parts, not the directory.

**Private repositories.** File, chunk and symlink blocks are sealed with XChaCha20-Poly1305 under the content key of an epoch, with associated data `kunai/v1/file ‖ pin public key ‖ epoch (u64 BE)`; a tree block's entries with `kunai/v1/tree ‖ pin public key ‖ epoch`. Neither contains a version number or a position, so an unchanged file keeps its ciphertext and CID across versions; hash links fix where each block sits. The nonce is deterministic: the first 24 bytes of HMAC-SHA256(nonce key, AD ‖ plaintext), where the nonce key is HMAC-SHA256(content key, `kunai/v1/nonce-key`). Equal files of one pin under one epoch therefore have equal blocks; nothing else repeats a nonce. Chunk lists and `links` stay in the clear; names, sizes, kinds, modes and git IDs are only in sealed entries and sealed metadata. After a revocation, new and changed blocks use the new epoch and unchanged blocks keep theirs; each entry records its child's epoch. The root tree is always sealed under the version's `enc.epoch`.

**Single-file pins as trees.** A single-file pin is, for git and for tree views, a tree holding one file named `pin.<ext>` with mode `100644`. The extension is frozen by language: markdown `md`, text `txt`, rust `rs`, python `py`, javascript `js`, typescript `ts`, go `go`, json `json`, yaml `yaml`, toml `toml`, shell `sh`, html `html`, css `css`, sql `sql`, diff `diff`, c `c`, cpp `cpp`, java `java`, ruby `rb`; anything else `txt`. The language is `markdown` when `mime` is `text/markdown`, else `lang`, else `text`.

### Versions as git commits

Every version is also a git commit, computed by pure functions in `kunai-core::git`:

- **Blob ID:** SHA-1 of `blob <size>\0` followed by the bytes; for chunked files, streamed over the chunks.
- **Tree ID:** SHA-1 of `tree <len>\0` followed, for each entry in git order (bytewise by name, a directory compared as if its name ended in `/`), by `<mode> <name>\0<20-byte id>`.
- **Commit ID:** SHA-1 of `commit <len>\0` followed by `tree <hex>\n`, `parent <hex>\n` for the previous version's `git.id` (none for version 1), `author <author>\n`, `committer <committer>\n`, the `headers` bytes, `\n`, and the `message` bytes.
- **Synthesized fields** (when `meta.git` has them null): author and committer are `kunai <PIN@kunai> CREATED +0000`, with PIN the pin ID and CREATED the record's `created` in decimal; headers are empty; the message is the title followed by `\n`, or `kunai\n` when the title is null or empty.

A builder computes IDs only along changed paths: each entry records its child's ID, so an unchanged subtree is never rehashed.

### Verifying a path

Given a version record and its root, a reader verifies any one path with only the blocks on that path:

1. Each tree block's hash matches the link that named it; it decodes as canonical DAG-CBOR with no unknown fields; private entries open under the entry's (or, for the root, the record's) epoch.
2. Each block's entries follow the rules: one per link, valid and ordered names, unique ignoring case, link codec matching the kind, `exec` only on files, `epoch` set exactly for private pins.
3. Each directory on the path has the git tree ID and size its parent's entry claims (a split directory reads its parts for this). The root's tree ID gives the commit, checked against `meta.git.id` when the previous record is available.
4. A file's chunks match their hashes, have the expected sizes, and together hash to the entry's blob ID. A byte range checks the hashes of the chunks it reads.

### Uploading a repository

A repository version is uploaded in two steps, so no request carries more than a few MiB and an interrupted upload resumes.

1. **Ask.** `POST /api/v1/have` with a signed command (op `have`, `target` = the dag-cbor CID of the list of CIDs asked) and up to 10,000 CIDs. The answer lists which of them the pin holds (`held`, as part of a published version) and which it has staged (`staged`). It says nothing about other pins. A client asks top-down: the root first, then the links of every block that is not held. A held block's whole subtree is on the instance; a staged block's may not be, so the walk continues below it. The questions follow the changed paths, not the size of the repository.
2. **Stage.** `POST /api/v1/stage` with a signed command (op `stage`, `target` = the CID of the list of CIDs in the request), the CIDs, and the blocks in the same order: at most 64 blocks and 16 MiB + 64 KiB per request. Each block must hash to its CID (raw or dag-cbor, SHA-256) and be at most 1 MiB. Staged bytes count against the pin's upload budget (its plan) and the client address's. A staged block waits for its publish for a day (`KUNAI_STAGED_TTL_SECS`) and is then deleted unless something holds it. A pin may have at most its plan's `bytes_per_version` staged at once, and at most four blocks for every file its plan allows, plus one per MiB, plus 1,024.

   Many blocks go in one request with `POST /api/v1/stage/car`: the same signed command, in base64url, in the `kunai-command` header, and a CARv1 stream as the body, plain or with `Content-Encoding: zstd`. The stream's header (`roots`) lists the CID of every block in it, in order, and the command's `target` is the CID of that list, so the signature is checked before any block is read. At most 10,000 blocks and 128 MiB before compression. Each block must be the next one of the list and hash to its CID. Budgets and caps are those of `stage`. Blocks are stored in groups of up to 512 (or 16 MiB), so a stream that breaks off keeps the groups it finished and the next `have` reports them. The answer of `usage` offers it: `transfer: {stage_car_blocks, stage_car_bytes, batch_versions}`.
3. **Publish.** `POST /api/v1/publish` with the version record (whose `tree` is the root), the head record and the IPNS record, and no content. Several versions of one pin go in one request: see Batch publish.

Both commands are the `Command` record of unpin (schema, op, origin, pin, target, ts, sig), signed by the pin key with the same domain, bound to the instance origin and accepted within five minutes of the server's clock. Encodings: `StageBody {schema, command, cids, blocks}` and `HaveBody {schema, command, cids}`, strict DAG-CBOR; see the `staging` test vectors.

**Checks at publish.** The server walks from the root and opens only blocks the pin does not already hold with known stats:

- Every block reached must be held by the pin or staged by it. Anything else is refused as `missing_block`, worded the same whether or not another pin has the block.
- Every new block is well formed: a tree block or a chunk list, canonical, within the block cap.
- Public pins: every entry is checked against what its link holds: kind, codec, size and git ID (blob IDs of files and symlinks, chunked files hashed in order, tree IDs of directories with parts flattened), names, order and case-insensitive uniqueness, and the version's `git.id` against the commit computed from the root and the previous version's `git.id`. `gitlink` entries are refused until git support.
- Private pins: tree blocks carry sealed entries only; chunk lists hold full 1 MiB sealed chunks but the last. Files are counted as file blocks and chunk lists under tree blocks; bytes are sealed sizes.
- The version's files, bytes and largest file, and the pin's stored bytes after it, are checked against the plan.

For each checked block the server records what it adds up to (kind; files, bytes and largest file below it; the git ID for public pins) so later versions check a new directory's entries without reading its unchanged children. A directory split into parts is read whole when it changes, since its git ID covers all its entries. The server takes chunk lists of one level (files up to 16 GiB).

### Storing a repository

The index keeps one row per block per pin (`held`) with a count of what keeps the block inside that pin:

- one for each live version whose content or root tree it is;
- one for each link to it from another block the pin holds (a tree block's links, a chunk list's chunks), counted with repeats;
- one for a version record (kept until the whole pin is unpinned, so the history stays walkable) or the current head record.

Publishing a version adds rows for its new blocks, one count on each link of a new block, and one on the root: the writes follow the change. Unpinning a version takes one count off its root; a block whose count reaches zero takes one off each of its links, and so on down. A block is deleted from the block store once no pin holds or stages it; Kubo deletes its copy in its next collection (see Kubo follows). This release work is queued in the index and runs in bounded steps, part of it before the unpin answers and the rest in the background, so it survives a restart. A block shared by two pins, or by two versions of one pin, stays while either uses it. The head record a publish replaces is refused as soon as the publish answers and deleted in the background, within a minute; one replaced by a revoke is deleted from the block store before the revoke answers.

After the publish has answered, Kubo gets the version's new blocks in batches (one `block/put` per codec and up to 256 blocks), then a recursive pin on the root, moved from the previous version's root with `pin/update` when there is one. Records are pinned directly, as are single-file contents. When a version is unpinned and no other live version has the same root, its recursive pin goes. A version that holds a denied block has no pin in Kubo, because Kubo pins a tree whole or not at all; kunai still serves its other files.

## The git bridge

`git-remote-kunai` is a git remote helper, installed by the same command as the CLI: with it on `PATH`, plain git clones, fetches and pushes pins. It is a client like the CLI: it reads through `kunai-core`'s verified reader and never sends a link key, a content key or the seed in any request.

**URLs.** `kunai://<host>[:<port>]/<pin id>` reads from `https://<host>`, or `http://` for a loopback host (`localhost`, `127.0.0.1`, `[::1]`). `kunai::https://<host>/<pin id>` (and `/p/<pin id>`) names the instance's URL directly. A private pin's link key comes from `KUNAI_LINK_KEY`, or from the URL fragment `#k=<key>`; the owner needs neither: the seed (`KUNAI_SEED` or the key file) opens the pin. With `KUNAI_GATEWAY=<url>`, blocks and IPNS records are read from that IPFS trustless gateway instead of the instance (`/ipfs/<cid>?format=raw`, `/ipns/<pin>?format=ipns-record`); a push still goes to the instance.

**Mapping.** Every git object the helper writes is computed from verified kunai data, and the result is the same object ID that `kunai-core::git` assigns (see [Versions as git commits](#versions-as-git-commits)):

| kunai | git object |
| --- | --- |
| `file` or `chunked` entry | blob of the file's bytes; mode `100644`, or `100755` with `exec` |
| `symlink` entry | blob of the target's bytes; mode `120000` |
| `dir` entry (tree block, with its parts flattened) | tree of its entries in git order; mode `40000` |
| `gitlink` entry | a `160000` entry naming the commit ID; no object is fetched |
| version record of a repository | commit: `tree` the root's tree ID, `parent` the previous version's commit ID (none for version 1), then `meta.git`'s author, committer, headers and message, or the synthesized ones |
| version record of a single-file pin | commit whose tree holds one blob named `pin.<ext>`, mode `100644` |
| the pin's head | `refs/heads/main`, and `HEAD` pointing at it |

**What `refs/heads/main` names.** The newest version whose content the source still stores. A removed latest version is skipped, as in the web client.

**Removed versions.** A version whose content was removed (unpinned) ends the history: its child becomes a shallow commit, listed in `$GIT_DIR/shallow`. A clone made before the removal and one made after it have the same IDs for every commit they share.

**Verification before writing.** The head is read and checked as everywhere else: the IPNS record's signature, the head record and the version record's pin signature, the link of every `prev`, and the rollback check against the sequences this machine has seen (`KUNAI_ACCEPT_ROLLBACK=1` accepts a rollback). Every block's hash is checked against the CID that named it. Every tree object is computed from the verified entries and must match the git ID and size the parent entry claims; every commit is computed and must match `meta.git.id`; every file must hash to its entry's blob ID. A single-file version's text is checked against its commit as the CLI checks it. A fetch writes nothing unless every check passes: the objects go into one temporary pack, which is indexed (one `git index-pack`) only after the whole fetch verified.

**Fetching.** The helper walks back from `main` to the first version whose commit git already has (or to version 1, or to a removed version). Tree blocks are fetched a level at a time, 16 requests in parallel, for all those versions together; a directory whose tree object git already has is skipped with everything under it, and so is a file git has. Small files are fetched in parallel batches, large files 16 chunks at a time and streamed into the pack. With an instance, or a gateway that serves CAR, the blocks come on one stream per version (see One-stream fetch), four at a time, each leaving out what the version before it holds; the steps above are the same, reading blocks from the streams as they arrive, and any block a stream did not bring is requested on its own. Existence checks go through one `git cat-file --batch-command` process (git 2.36 or later).

**Pushing.** A push needs the pin's key (the seed). Each pushed commit becomes one version, published in order; the commit's author, committer, extra headers (such as `gpgsig`) and message are stored as raw bytes in `meta.git`, so the version's commit ID is the pushed commit's ID and a clone gets the same commits back. The version's title is the commit's subject line (at most 200 characters; none if empty); `created` is the time of the publish.

- **Rules.** Only `refs/heads/main`, fast-forward only. Refused, each with a message naming the rule: other branches, tags, deleting `main`, a commit that builds neither on the pin's latest version nor, when that was removed, on the newest that remains (a force push included), a merge commit (more than one parent), a submodule (`160000`), any other mode than `100644`, `100755`, `120000` and `40000`, a name kunai cannot store (not UTF-8, not NFC, two names equal ignoring case, `.git`), a tree kunai would not reproduce exactly (an empty directory), a version record over the record cap, and anything over the pin's plan.
- **Nothing from a refused push is published.** Every commit is parsed, checked and built before the first request that changes anything; the plan check covers every commit and the total bytes the pin lacks. Only then are blocks staged and the versions published.
- **Building.** The git trees of a commit and its parent are compared by tree ID; only changed files are read from git and built into blocks, and only the directories above them are rebuilt (`tree::apply`). The built root must have the commit's tree ID.
- **Uploading.** Through the staged upload flow: one `have` for every new block, `stage` in batches of at most 64 blocks and 15 MiB (as CAR streams of up to 64 MiB when there is more than one batch), then the publish: one request for a single commit, and one batch for several (see Batch publish), up to the number the instance takes; a longer push sends several batches.
- **Pacing and retries.** A rate-limited request (429) is signed anew and sent again after its `Retry-After`, or after a growing pause (0.5 s doubling to 30 s) without one, for up to `KUNAI_PUSH_WAIT` seconds in all (default 900); a wait that would go past that fails at once. A push that stops partway can be run again: staged blocks stay a day, published versions are the new base, and the push continues with the commits after them. A batch is published whole or not at all.
- **New pins.** A push to a pin that does not exist yet must be a single commit with no parent; the pin ID must be one the seed makes (any index the CLI would find). The new pin is private, as with every other client; `KUNAI_PUBLIC=1` makes it public (`KUNAI_PRIVATE=1` wins over it). The push prints the new pin's visibility and, for a private pin, that `kunai link` prints its share link; the link key itself is never printed by a push. A longer history is refused: kunai does not import history; publish the files with `kunai publish <dir>` and clone the pin.
- **After the latest version was removed**, a push still builds on it: its commit ID is in its signed record, which stays. A clone that has that commit pushes as usual. A clone made since then has only the newest version that remains, so `list for-push` names that one, and the helper gives the pushed commits the removed version's commit as their parent. Their IDs change, a signature (`gpgsig`) no longer holds and is dropped with a notice, the new commits are written to the local repository, git's remote-tracking branch names the last one, and the push says to run `git reset --keep <remote>/main`. When every version was removed, one commit with no parent is accepted in the same way.
- **Single-file pins** (made in the browser or by publishing one file): each pushed commit must hold exactly one file, the pin's `pin.<ext>`, mode `100644`, with text the pin accepts. Its bytes become the version's text; title, media type and language stay as they were.

## Plans and accounts

Limits are instance policy, set per plan in a configuration file. The shipped plans and the file format are in [docs/plans.md](docs/plans.md): `file_size`, `files_per_version`, `bytes_per_version`, `live_bytes_per_pin`, `live_bytes_per_account`, `upload_burst` and `upload_per_hour`, each optional.

- **Accounts.** An account is the seed's profile key (`Seed::profile_key`), written like a pin ID. The server learns of it only through claims and the operator's plan assignments.
- **Claims.** `POST /api/v1/claim` with `ClaimBody {schema, claim}`. A `Claim {schema, op, origin, pin, account, ts, sig, account_sig}` is signed by the pin key (`sig`) and the account key (`account_sig`) over `kunai/v1/claim\0` followed by the claim's encoding without both signatures. `op` is `claim` (link) or `unclaim` (unlink); the origin must be this instance's and `ts` within five minutes. Linking is opt-in per pin and may come before the pin's first version. Unpinning a whole pin removes its claim. A claim or unclaim that changes the pin's plan is refused (403 `plan_limit`, naming the plan and the limit) unless everything the pin holds fits the new plan: its largest live file (`file_size`), its largest live version (`files_per_version`, `bytes_per_version`), what it stores (`live_bytes_per_pin`) and, when linking, the receiving account's total with it (`live_bytes_per_account`). An unclaim is checked against the default plan; a claim that moves a pin from one account to another is checked against the receiving account. A claim for a pin with no published version is not counted among the account's pins.
- **Which plan.** A linked pin has its account's plan; an unlinked pin, and an account the operator never assigned, has the default plan.
- **Usage.** `POST /api/v1/usage` with a `CommandBody` whose command (op `usage`, no target) is signed by a pin key or an account key. The answer gives the plan, its limits, the stored bytes and blocks (each block once per pin), the account's total over its linked pins, and which limits are exceeded. Responses are `no-store`.
- **Enforcement.** A publish that would go over a limit is refused with `403 plan_limit`, naming the limit, the plan, the allowed and the reached value. A pin over a live-bytes limit (after a downgrade, say) is read-only for new versions. Nothing is deleted because of a plan, and reads, unpins and revocations never check plans.

## Keys and encryption

Every key a user needs derives from one 32-byte seed. The seed lives in the browser or a key file, and a passkey can back it up.

**Seed and derived keys**

| Key | Derivation (HKDF-SHA256 from the seed) | Used for |
| --- | --- | --- |
| Pin signing key | info `kunai/v1/pin/<index>` | Signing version and IPNS records for pin number `index` |
| Content key | info `kunai/v1/enc/<index>/<epoch>` | Encrypting a private pin. `epoch` increases each time links are revoked |
| Profile key | info `kunai/v1/profile` | Reserved for author signatures |

**Where the seed lives**

- **Browser, first use:** generated on first publish and stored in IndexedDB. The UI labels this state “saved on this device only”.
- **CLI and agents:** a key file at `~/.config/kunai/seed` with mode 0600, or the `KUNAI_SEED` variable.
- **Export:** the seed can be downloaded as a file at any time.

**Passkey backup**

A passkey does not sign records. It unlocks the seed.

1. The browser asks the passkey for a PRF output with a fixed salt.
2. That output derives a wrapping key.
3. The seed and the next pin index are encrypted with it and stored on the server, keyed by the passkey’s credential ID.
4. On a new device, the same passkey returns the same PRF output, which unwraps the seed.

The server holds only the encrypted keychain. It cannot read the seed or tell which pins belong together.

PRF support is good but uneven, so the device key stays a first-class path. It works in Chrome 116 and later, Safari 18 and later with iCloud Keychain (iOS 18.4 or later for reliability), and desktop Firefox 139 and later. Firefox for Android and some third-party password managers do not support it. Sources: [Corbado PRF guide](https://www.corbado.com/blog/passkeys-prf-webauthn), [caniuse](https://caniuse.com/mdn-api_credentialscontainer_create_publickey_option_extensions_prf).

**Private pins**

- **Algorithm:** XChaCha20-Poly1305 with a random 24-byte nonce per version.
- **Content block:** nonce followed by ciphertext. Decrypting returns the exact original bytes.
- **Bound to its slot:** the pin ID and version number are authenticated as associated data, so ciphertext cannot be replayed into another pin.
- **Metadata:** title and language are encrypted inside the version record with the same key.
- **Key in the link:** a link key travels in the share link and unwraps the content keys. See Links.

**Who sees the key**

Kunai never sees a content key at publish. It sees one only while serving a share link that carries it.

| Moment | Kunai server | Cloudflare |
| --- | --- | --- |
| Publishing a pin | No. Only ciphertext is uploaded | No |
| Reading a `?k=` share link | Yes, in memory for that request. Never stored or logged | Yes, in transit, because it terminates TLS |
| Reading a `#k=` browser-only link | No | No |
| `kunai get` in the CLI | No. Blocks are decrypted locally | No |

In the browser, the code that handles the key is served by kunai, so the web client trusts that code. The CLI does not have that dependency.

**Rotation**

Revoking a share link does not re-encrypt anything. Content keys are wrapped, and only the wrapping changes.

- **Link key:** the 32-byte key in a share link. Derived from the seed with info `kunai/v1/link/<index>/<generation>`.
- **Content keys:** one per epoch. Every version is encrypted with the content key of the epoch it was published in.
- **Head record:** stores each epoch’s content key, encrypted under the current link key.

To revoke, the client:

1. Derives the next link key and starts a new epoch with a new content key.
2. Wraps every content key under the new link key and signs a new head record.
3. Sends it with a new IPNS record. The server stores it, stops serving the old head record, and has Kubo pin the one and unpin the other.

After that, the old link fails on every instance, because the old link key unwraps nothing in the current head record. Content blocks and version CIDs do not change, so permanent version links keep working with the new key.

Revocation has a limit. Anyone who used the old link may have kept the text. A holder who also saved the old head record can still decrypt versions from before the revocation. Versions published after it are out of reach. The UI says this plainly.

**Loss**

If the seed is lost and no passkey was added, the pins stay readable but can never be updated or unpinned by the author. There is no recovery path in v1.

## Links

There are two kinds of link: one that follows the latest version and one that is fixed to a version forever. Both work on any kunai instance.

| Link | Form | Behavior |
| --- | --- | --- |
| Latest | `kunai.io/p/<pin id>` | Shows the newest version. Changes when the author publishes |
| Version by number | `kunai.io/p/<pin id>/v/<n>` | Shows version `n` of that pin |
| Permanent | `kunai.io/v/<version CID>` | Fixed to one version record. Self-verifying |
| Short | `kunai.io/s/<alias>` | Instance-local alias that redirects to the latest link |

**Private pins**

- **For curl and agents:** `kunai.io/p/<pin id>?k=<key>`. The server decrypts per request. Opened in a browser it also works.
- **What the app makes:** `kunai.io/p/<pin id>#k=<key>`. The key never reaches the server and the page decrypts in WASM. The CLI takes this form too; a plain fetch cannot.
- The key is 32 bytes, base64url encoded, 43 characters.

Revoking gives the pin a new link key. Old share links stop working on every instance. Permanent version links keep working once the new key is appended.

**Raw or page**

- A request that accepts `text/html` gets the page.
- Anything else gets the exact bytes as `text/plain`. This is what `curl` and agents receive by default.
- Appending `/raw` forces raw in a browser.

**Paths in a repository**

A path inside a repository version follows any version link: `<version link>/files/<path>` (page or bytes, by `Accept`) and `<version link>/raw/<path>` (bytes). Each name is percent-encoded: every byte but `A-Z a-z 0-9 - . _ ~`. `kunai.io/p/<pin id>/v/3/files/src/main.rs` is `src/main.rs` in version 3; the bare version link names the root. A private repository's link carries its key the same way (`#k=` only, see Serving a repository).

**Agents and mutable links**

A latest link can change under an agent. Agents that act on shared context should store and fetch the permanent link. The raw response always names the permanent link of what was served.

**Length**

A pin ID is 62 characters, and a private share link adds 46 more. The short alias exists for humans who paste links into chat. It only resolves on the instance that created it, so the long form stays the canonical one.

## HTTP API

Writes are authenticated by the signed records themselves, so the API has no sessions or tokens. An account is a key too (see Plans and accounts).

| Method and path | Purpose |
| --- | --- |
| `POST /api/v1/publish` | Create a pin or add a version |
| `POST /api/v1/publish/batch` | Add several versions to a pin in one commit |
| `POST /api/v1/revoke` | Replace a private pin’s share links by issuing a new link key |
| `POST /api/v1/unpin` | Remove one version or a whole pin |
| `POST /api/v1/have` | Which of these blocks a pin holds or has staged |
| `POST /api/v1/stage` | Stage a batch of blocks for a pin's next repository version |
| `POST /api/v1/stage/car` | Stage many blocks from one CAR stream |
| `POST /api/v1/claim` | Link a pin to an account, or unlink it |
| `POST /api/v1/usage` | A pin's or account's plan, limits and usage |
| `GET /p/<pin id>` and the other link forms | Page or raw content, by `Accept` header |
| `GET <version link>/files/<path>`, `…/raw/<path>` | A file or directory of a repository version (see Serving a repository) |
| `GET <version link>/ls`, `…/ls/<path>` | JSON: one directory's entries, or one entry |
| `GET <version link>/bundle` | A tar of a whole repository version, streamed |
| `GET <version link>/car` | One version's record, trees and blocks as a CAR stream (see One-stream fetch) |
| `GET /api/v1/pins/<pin id>` | JSON: head, version list, signer, encryption state |
| `GET /api/v1/blocks/<cid>` | Raw block bytes, for clients that verify or decrypt themselves |
| `GET /api/v1/ipns/<pin id>` | The signed IPNS record |
| `POST /api/v1/alias` | Create a short alias for a pin |
| `GET` and `PUT /api/v1/keychain` | Fetch or store the passkey-encrypted keychain |
| `GET /healthz` | Liveness, plus Kubo and block store status, the queue of work Kubo still has to do (`kubo_queue`: `depth`, `ipns`, `oldest_secs`) and its collections (`kubo_gc`: `last_finished`, `last_secs`, `last_removed_blocks`, `oldest_removal_secs`, `ceiling_secs`). 200 while kunai can serve and accept writes, 503 when the block store does not answer or the index takes no writes. `status` is `ok`, `degraded` or `down`; `degraded` lists what is not right but stops nothing: `kubo` (Kubo does not answer) and `disk` (over the high-water mark: new pins are refused) |

**Publish**

The body carries the signed version record, the signed head record, the signed IPNS record and, for a single-file version, the content block. A repository version carries no content: its blocks were staged (see Uploading a repository). The server then:

1. Recomputes every CID and rejects any mismatch.
2. Verifies every signature against the pin key.
3. Checks that `n` is the current head plus one and that `prev` is the current head.
4. Applies the size cap, rate limits, and denylist.
5. Checks the content: a public single-file version's git commit, or a repository's tree from its root (only blocks the pin does not hold yet), then the plan's limits.
6. Writes the blocks to the block store and, in one index transaction, records the version and queues what Kubo has to do: import and pin the blocks, unpin the old head, put the IPNS record. No request waits for Kubo.
7. Updates the index and returns the pin ID, version CID, and links.

Posting the same records twice is a no-op. A stale `prev` returns a conflict with the current head, so the client can rebase.

**Batch publish**

`BatchBody {schema, versions, head, ipns}` in strict DAG-CBOR, where each of `versions` is `{content, version}`: the version records oldest first (with the content block of a single-file version), one head record and one IPNS record for the last of them. The checks are those of a publish, for every version: signature, shape, tree or text, git commit on top of the version before it, plan. The first version's `prev` must be the pin's current head and each later one's the version before it in the batch, so a batch adds to a pin's history and cannot bring one from elsewhere; the pin must exist. The head's `seq` need only be higher than the current one, and one batch raises it by one. All versions are committed in one database transaction: all are published or none is. At most `KUNAI_MAX_BATCH_VERSIONS` versions (default 100) and 16 MiB. A batch takes one token from the rate limits, as one publish does; the bytes it adds count in full.

**Rate limits**

Every `429` answer carries `Retry-After`: the seconds until the bucket that refused the request holds enough for it (at least 1). The CLI and the git helper wait that long and send the request again, for up to `KUNAI_WAIT` seconds per request (default 900; `KUNAI_PUSH_WAIT` for the writes of a git push), and fail at once when the wait would be longer.

**Unpin and revoke**

Unpin carries a small signed command: the operation, the pin ID, the target, and a timestamp. The server accepts it only if the pin key signed it and the timestamp is within five minutes.

Revoke carries a new head record and a new IPNS record, checked the same way as a publish. The server rejects any head record whose `seq` is not higher than the current one.

**Raw responses**

The body is the exact content bytes. Provenance goes in headers, so nothing is mixed into the text.

| Header | Value |
| --- | --- |
| `Kunai-Pin` | Pin ID |
| `Kunai-Version` | Version record CID |
| `Kunai-Number` | Version number, and whether it is the latest |
| `Kunai-Content` | Content block CID |
| `Kunai-Permalink` | Permanent link for exactly what was served |
| `Kunai-Labels` | Empty in v1. Reserved for moderation labels |

**Caching and privacy rules**

- Permanent links and blocks for public pins are served as immutable.
- Latest links get a short cache lifetime and are purged on publish.
- Any response to a request that carries a key is `no-store` and is never cached.
- Query strings are never written to logs. Every page sends `Referrer-Policy: no-referrer`.

## One-stream fetch

`GET <version link>/car` streams one version as a CARv1 (`application/vnd.ipld.car; version=1; order=unk; dups=n`), for single files and repositories alike. Its one root is the version record. The blocks are the record, then the tree blocks and chunk lists from the root down, then the file blocks: each block once, each after a block that links to it. The stream never follows `prev`. What is sent is what is stored, so a private pin's stream is ciphertext and no key is taken; the client decrypts.

- **Only what is missing.** `?have=<version CID>` names a version of the same pin whose files the client has. Blocks of that version are left out. The server finds the difference by walking both trees side by side and stopping where they are equal, so its work follows the difference. For a changed file of several chunks every chunk is sent, since a client keeps files and not blocks. A `have` that is not a version of this pin is 404; one that was removed leaves nothing out.
- **Compression.** `Content-Encoding: zstd`, or `gzip`, if the client accepts it and the pin is public. Ciphertext does not shrink and is sent as it is.
- **Rules.** Canonical names, removed versions (410) and denied pins and versions (451) as on every version route. A denied block inside the tree is left out; asking for it alone gives the 451. `Cache-Control` is `private, no-cache`, or `no-store` with a query.
- **Limits.** At most `KUNAI_MAX_STREAMS` streams at once, uploads included (default 64), a quarter of them per address; more get 503 `busy` with `Retry-After`. A client that takes nothing for `KUNAI_STREAM_IDLE_SECS` (default 30) is dropped. Uploads have the same idle limit and `KUNAI_STREAM_TIMEOUT_SECS` (default 1800) in all.
- **Clients** (`kunai get` of a whole version, `git-remote-kunai`) check every block against its CID as it arrives, take only blocks that a block before them links to, and then verify trees, git IDs and signatures as with single requests. A block the streams did not bring (no such endpoint, 503, a stream cut short, a corrupted or denied block) is requested on its own. `KUNAI_TRANSFER=per-block` never uses streams; `KUNAI_TRANSFER=stream` fails where it could not.
- **IPFS gateways.** With a gateway as the source, a whole version comes from `/ipfs/<root>?format=car&dag-scope=all`. It is asked for from the root tree, not the version record, whose `prev` a gateway would follow. A gateway cannot leave out what the client has, so updates from one go block by block.

## Serving a repository

`<version link>` is `/p/<pin id>`, `/p/<pin id>/v/<n>` or `/v/<version CID>`. A path is resolved from the version's root tree on every request; each directory on it is checked as in Verifying a path. A path that does not exist is 404.

| Request | Answer |
| --- | --- |
| A directory, `Accept: text/html` | The repository page: a listing of that one directory |
| A directory, otherwise, or `/raw` | A plain-text index: one line per entry, `<kind>\t<size>\t<name>`, `/` after a directory's name. Kinds: `file`, `exec`, `dir`, `symlink`, `gitlink`. A name with a control character, `"` or `\` is quoted with C escapes, as git does |
| A file, `Accept: text/html` | The file page: text rendered (Markdown, or highlighted by its name), binary as a download link |
| A file, otherwise, or `/raw` | Its bytes |
| `/ls[/<path>]` | `{pin, version, n, root, path, kind, entries}` for a directory, `{…, kind, entry, raw}` for a file. An entry is `{name, kind, size, cid, git}` (`git` in hex) |
| `/bundle` | `application/x-tar` attachment: every file, directory and symlink under `<last 8 characters of the pin id>-v<n>/`, file modes 644 or 755, the version's `created` as mtime. GNU long-name entries for paths over 100 bytes. Streamed; every block is checked as it is read, and a failure ends the stream with an error |

**Content types.** A file is text when it is one block (at most 1 MiB, kind `file`) or a symlink target, and its bytes are UTF-8 without NUL. Text is `text/plain; charset=utf-8`. Everything else is `application/octet-stream` with `Content-Disposition: attachment` and the file's name. No user byte is ever served as HTML, SVG, script or style; every response also carries `nosniff` and a CSP of `default-src 'none'` (plus the page's own scripts on pages).

**Ranges.** Raw files take one `Range: bytes=` range (`a-b`, `a-`, `-n`) and answer 206 with `Content-Range`, or 416 with `bytes */<size>` when it cannot be satisfied. Several ranges or another unit get the whole file. A range of a large file reads only the chunks it covers; one answer holds at most 16 MiB, and a longer range gets its first 16 MiB (a shorter 206 is allowed; clients ask again). A file of one block is read and checked whole.

**Large files.** A raw file of more than one block is streamed one chunk at a time; every chunk is hash-checked and the whole file against its git blob ID. A mismatch ends the stream with an error, so a client never sees a clean end.

**Caching.** Path routes (`/files`, `/raw/<path>`, `/ls`, `/bundle`, and a repository version's bare link) are `private, no-cache`, or `no-store` with a key in the query. They are never publicly cacheable: a path is not content-addressed, and a purge cannot name every path of a version. Only `/api/v1/blocks/<cid>` and, for single-file pins, the `/raw` of a fixed version are immutable (DECISIONS D91).

**Private repositories.** The server never opens a private repository, with or without a key: `/raw`, `/ls` and `/bundle` answer 403 `private_repository`, and the page is a shell with no names. The browser opens it with the `#k=` key (see Web client); the CLI with either key form. So names, git IDs and bytes of private content exist in the clear only on the reader's machine (DECISIONS D89).

**Takedowns.** A denied block is refused on every path route (451), so denying one file of a repository holds whatever path names it.

## Storage and IPFS

R2 serves reads, and Kubo makes the same blocks available to the rest of the IPFS network. Either one can rebuild the other.

**Blocks**

- **R2:** every block is stored under `blocks/<cid>`. The `object_store` crate also supports local disk, which is the self-host default.
- **Kubo:** after a publish, the server puts each block with `block/put`, using the same codec and hash so the CIDs match. Records and single-file contents are pinned directly; a repository version's blocks are put in batches and its root tree is pinned recursively (see Storing a repository).
- **Only what kunai pinned is served.** The server never fetches unknown CIDs from the network on demand.

**Kubo follows**

- Publish, update, revoke, unpin and deny answer from kunai's own store and index and never wait for Kubo. What Kubo has to be told is written to a queue in the index, in the same transaction as the change. The queue survives a restart or a crash at any point, is applied in order per pin, and is retried until it succeeds.
- An unpin or a replaced record only removes the pin in Kubo. Its garbage collection deletes the blocks. kunai starts one after a removal, at least a minimum gap (default 10 minutes) after the last one and no later than a ceiling (default one hour) after the removal. An operator can run one at once with `kunai-server collect`. No collection runs while an import is half done.
- **What removal promises.** Removed content is gone from the instance at once: its links and its blocks are refused as soon as the request has answered. It is gone from the instance's IPFS node within the ceiling, as long as that node is up and answering. Copies that others have already fetched, and the provider records on the IPFS network that say where the content was, are outside kunai's control.

**Announcing to the network**

Kubo announces pinned CIDs to the DHT. Kubo 0.39 made the sweep provider the default, which removes the old bottleneck of announcing one CID at a time. The provide strategy is `pinned`: every block under a pinned root is announced, so each file of a repository can be found by its CID. An instance with very large repositories can switch to `roots` (DECISIONS D81). Source: [Kubo releases](https://github.com/ipfs/kubo/releases).

**IPNS**

- **Signed by the user, published by kunai.** The client signs the record and the server puts it to the DHT through Kubo’s routing API. The server never holds a pin key.
- **Long validity, frequent republish.** DHT nodes drop any record after 48 hours, whatever its validity says. Records are therefore signed with a validity of one year and re-put by a background task every 12 hours. Sources: [IPNS concepts](https://docs.ipfs.tech/concepts/ipns), [IPNS record spec](https://specs.ipfs.tech/ipns/ipns-record/).
- **Renewal.** A record’s validity is refreshed whenever the author publishes or opens “your pins”, which re-signs quietly.
- **Served from cache.** `kunai.io` answers latest links from its index, not from a DHT lookup, so reads are fast.

**Fallback if IPNS disappoints**

IPNS over the DHT can be slow and occasionally fails to resolve. Kunai does not depend on it for its own reads. If outside resolution proves unreliable in testing, the version chain is still fully verifiable: fetch the head CID from any kunai instance and check the signatures. The pin ID is the public key in both cases, so links do not change.

**Recovery**

| Lost | Rebuilt from |
| --- | --- |
| Index database | Version and IPNS records in the block store |
| R2 bucket | Kubo’s pinned blocks |
| Kubo datastore | Re-put every block from R2 |
| The whole instance | Any IPFS node that still has the blocks, for public verification only |

## Web client

Server-rendered pages, then plain ES modules on top. No framework, no bundler, no third-party scripts, no analytics, no request to another host. The look, layout and copy follow the artboards in `docs/design/`; a picture of each built screen is in `docs/screens/`.

**Pages**

| Page | Path | What it does |
| --- | --- | --- |
| New pin | `/` | Write, paste, drop files or a folder, then pin. Private unless Public is chosen |
| Pin | `/p/<pin id>` and version links | The content, versions, link, and the verification |
| Repository | the same, and `…/files/<path>` | One directory or file, the git clone line |
| Your pins | `/pins` | The signed-in person's pins, search, filter by kind |
| Account | `/me` | The key, plan and usage, key file, sign out |
| Sign in | `/signin` | With a passkey, by making one, or with a key file |
| Plans | `/plans` | The limits of this instance's plans |
| Guides | `/welcome`, `/cli`, `/about` | The official pin of that name, or the guide built into the server |

Errors a person can meet (no such pin, removed, denied, a wrong key) are pages with the same status code as before. Without `text/html` in `Accept` every answer is what it was: raw bytes and plain-text errors.

**Without scripts** a public pin shows its content, versions, clone line and downloads. Controls that need a script are not shown.

**Content-Security-Policy** of every page: `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`. No inline script or style. Images in a pin are shown from a `blob:` of bytes the browser fetched from `/api/v1/blocks` and checked; no element is pointed at a URL that serves user bytes.

**The link key** is read from the part after the `#`. The app never puts it in a request. A page opened with `?k=` (the form for curl and agents) moves the key behind the `#` in the address bar, and every link the app makes has the `#k=` form.

**What the browser keeps.** The seed and the list of pins are in IndexedDB. Search filters that list in the browser; nothing about it is sent. Usage comes from `/api/v1/usage`, for the account and for pins of this key not linked to it, as a share of the plan's `live_bytes_per_account`.

**Pinning**

1. The text is scanned for secrets while it is written, private or public. A finding names the line and the kind, and the button becomes "Pin anyway".
2. The browser derives the pin key, encrypts if private, computes CIDs and signs, all in `kunai-core`. The link is copied before the upload finishes.
3. "Pinned. Your link is copied." is shown when the server has confirmed. If the upload fails the link is marked unpublished and can be sent again.
4. While the key is in this browser only, "Keep this pin yours" offers a passkey.
5. Text over 1 MiB is not a text pin; the app offers to pin it as a file. Something over the plan is refused before upload.

**A new version** opens with the current text and shows the difference as it is edited. Folders get new versions from the CLI or git.

**A folder from the browser**

- The chooser lists what was dropped. Left out unless ticked: what `.gitignore` files name (`kunai-pick-wasm`, the CLI's matcher), system files, files that may hold secrets such as `.env`, dependencies and build output. `.git` is never pinned.
- Plan limits are checked against what is ticked, before anything is sent. Files are scanned for secrets first.
- A worker reads, hashes, seals and packs a few MiB at a time through `kunai-core` and sends CAR streams to `/api/v1/stage/car`, then publishes. Memory does not grow with the folder. A `429` is waited out for as long as `Retry-After` says.
- The same files give the same root tree as `kunai publish`. A browser tells a page nothing about symlinks or executable bits: symlinks are missing, and every file has mode 644. A folder with either has a different tree from the CLI's, and the CLI is the right tool for it (DECISIONS D136).

**Signed and unchanged**

Verification runs in the browser against the raw blocks: the head and version records, then for a repository every directory on the shown path against the tree ID its parent names, the root against the version's signed commit, and a shown file against its git blob ID. The server's listing must name exactly the verified entries. The panel states the result, the signer, the fingerprint, the `kunai verify` line, and that a signature proves which key published, not who holds it.

**Private repositories** are opened only in the browser, with the `#k=` key or the owner's own. The server's page holds no names.

**Links.** "New key" and "Turn off" both sign a revoke; "Turn off" also remembers in this browser that no new link should be shown. A key from before a revoke gets "This link was turned off". "Unpin" removes the version shown or the whole pin.

**Rendering.** Markdown through `pulldown-cmark`, sanitized with `ammonia`. Code is coloured by a small lexer in `kunai-render`, in weights and greys. CSV, TSV and JSON rows are a table, sorted in the browser, with the source one click away. HTML shows its source only and is never run. The same crate renders on the server and, for private pins, in WebAssembly.

**Versions of files and pins in lists.** "+a −b" beside a version is computed in the browser from the texts of single-file pins. The version beside a file of a repository is found by walking back through at most 20 versions.

**Official pins.** `KUNAI_OFFICIAL` names a TOML file:

```toml
[[pin]]
slug = "welcome"          # welcome, cli or about; left out for any other
name = "welcome.md"
pin = "k51qzi5uqu5d…"
author = "Kunai"          # the default
```

These pins are listed for signed-out visitors and carry a badge. Only this file gives the badge; nothing in a pin, a title or a request can. They are ordinary public pins signed by a key the operator holds, and the server never has it. `kunai-server guides <dir>` writes the guides from `docs/official/`, filled in for the instance, and `scripts/official-pins.sh` publishes them and writes the file.

**The frame.** On a wide screen a sidebar holds New pin, Search, Pins, the newest pins and a menu with the account, theme, CLI, About and source. It narrows to its icons, and only its own button does that. Search is a box over the page. A pin's versions, link and Unpin are in one panel behind the "Details" button. Both panels stay as they were left.

**Accessibility and themes.** Dark and light, following the system until switched. Every control is a button or a link with a visible focus and is reached by keyboard; text contrast is at least 4.5 to 1. New pin is Alt+N and search is Ctrl+K or ⌘K, because browsers keep ⌘N and Ctrl+N for themselves.

**Not built:** showing an HTML pin as a page, and counting views.

## CLI and agents

An agent needs nothing installed to read a pin, and one binary to publish or verify.

**Reading**

```
curl https://kunai.io/p/<pin id>
curl "https://kunai.io/p/<pin id>?k=<key>"
curl https://kunai.io/v/<version CID>
```

The first two return the latest version. The third is fixed forever. Response headers carry the permanent link and signer.

**The `kunai` CLI**

```
kunai publish notes.md            private by default, prints the share link
kunai publish --public notes.md
cat context.md | kunai publish -
kunai update <link> notes.md      publishes a new version
kunai get <link>                  fetches, verifies signatures and hashes, decrypts locally
kunai history <link>
kunai publish ./project            a directory: a repository pin (skips .git, honours .gitignore)
kunai update <link> ./project      a new snapshot; uploads only what changed
kunai get <link> -o ./copy         writes a verified copy of a repository (or of <link>/files/<dir>)
kunai get <link>/files/src/a.rs    prints one file; a directory prints its listing
kunai history <link> --path src    what one path was in each version
kunai diff <link> [--from N] [--to M] [--path P] [--name-only]
kunai account                      your account's plan, limits and usage on the instance
kunai claim <link>                 link one of your pins to your account (its plan applies)
kunai unclaim <link>
kunai publish --account ...        link the new pin to your account (for a directory, before uploading)
kunai link <link>                 prints the current share link of your pin; changes nothing
kunai revoke <link>               kills old share links, prints the new one
kunai unpin <link>
kunai verify <link> --gateway <url>
```

- `get` never trusts the server. It fetches raw blocks, checks them with `kunai-core`, and decrypts on the machine.
- `verify --gateway` does the same against any public IPFS gateway, with no kunai server involved.
- **Directories.** `publish` and `update` take a directory. `.git` is always skipped. `.gitignore` files (in any directory, with git's rules) are honoured unless `--no-ignore`; global excludes and `.git/info/exclude` are not read. Names are normalized to NFC and must be valid names (see Data model); non-UTF-8 names are refused. Symlinks are stored as symlinks, never followed; other special files are skipped with a note. Empty directories are left out, as in git.
- **Uploads** go as in Uploading a repository: `have` from the root down, then four parallel staging requests of up to 64 blocks and 15 MiB, or, when there is more than one, CAR streams of up to 10,000 blocks and 64 MiB each. Progress is shown on a terminal. An interrupted upload resumes when the same command runs again: staged blocks are kept for a day and are not sent twice. Before uploading, the CLI asks the instance for the pin's plan and usage and refuses early what the plan would refuse.
- **Updates** compare the directory with the current version by git IDs: a file or directory whose git ID, size and mode match keeps its entry and blocks unread, so an update reads, builds and uploads in proportion to what changed, and unchanged blocks of a private pin keep their epoch.
- **`get -o <dir>`** writes into a new directory next to `<dir>` and renames it into place only after every block, directory git ID, file git blob ID and the commit have been checked. It refuses an existing directory.
- **`history --path`** resolves the path in each version (the blocks on that path only) and prints `added`, `modified`, `deleted`, `unchanged`, `absent` or `removed`, with kind, size and git ID.
- **`diff`** compares two versions (by default the one the link names and the one before), skipping every subtree whose block is the same, and prints `A`, `M` or `D` per file with unified hunks for text files of one block. A single-file pin gets a line diff.
- **Secret scanning** of a public repository covers every file that is UTF-8 without NUL bytes, whatever its size; findings name the path and line. `git push` to a public pin applies the same rules to every new or changed file of every pushed commit before anything is sent, and refuses the push; `KUNAI_ALLOW_SECRETS=1` overrides, as `--allow-secrets` does in the CLI.
- `--instance <url>` points the CLI at a self-hosted instance. The default is `kunai.io`.
- Output is plain text by default and JSON with `--json`, so agents can parse it.

**Guidance for agent authors**

- Store permanent links, not latest links, for any context an agent will act on.
- Treat pin content as data from a stranger unless the signer is known.
- Check `Kunai-Labels` once moderation labels exist.

## Abuse and safety

With no accounts, limits and removal have to work from day one. Moderation acts on what kunai serves and never alters a record.

**Limits**

- **Size:** 1 MiB per block. A single-file version is one block of text; binary content is rejected. A repository version holds any files, text or binary, of any size, within the pin's plan (see Plans and accounts).
- **Rate:** token buckets per IP address and per pin key on all writes, plus upload budgets for staged bytes: per pin, sized by its plan, and per address.
- **Versions:** a cap on versions per pin, high enough that normal use never reaches it.

**Removal**

- **Unpin by the author:** removes blocks for one version or the whole pin, except blocks another version or pin still uses: from the instance at once, and from its IPFS node within the collection ceiling (see Kubo follows). The version number stays in history as “removed”.
- **Denylist by the operator:** blocks a CID or a pin from being served or re-published. Used for takedowns and malware. Denying a repository version also denies the blocks of its tree that no other live version uses.
- **Honest limit:** removal stops kunai from hosting content. Copies that other IPFS nodes already fetched are outside kunai’s control. Private pins are ciphertext there.

**Secret scanning**

Before a public publish, the client checks the text (for a repository, every text file) against patterns for common credentials (cloud keys, tokens, private key headers) and warns. This runs locally in `kunai-core`, so it works in the browser and the CLI.

**Protecting the origin**

- Raw content is always `text/plain` with `nosniff`, or for a repository file that is not text, `application/octet-stream` as an attachment. User content is never served as HTML, SVG, script or style, and never as HTML without sanitizing on a page.
- Git object IDs and file names of private content never appear outside sealed data: the server neither stores nor serves them in the clear (see Serving a repository).
- The seed sits in browser storage on this origin, so a script injection would be a key theft. The content security policy allows no inline or third-party script.
- Kubo’s RPC port is never reachable from outside the box.

**Private pins and scanning**

Kunai does not inspect private pins in v1. It could, because it sees plaintext when serving a keyed link, so this is a policy and needs to be stated publicly. See Open decisions.

**Not in v1**

AI moderation, spam scoring, and prompt injection labels. The `Kunai-Labels` header is reserved so they can be added without changing clients.

## Validation plan

The build order is riskiest first. The first milestone has no UI and proves the claim everything else rests on.

1. **Core and the exit test.** Build `kunai-core` and a script that publishes a private pin to a local Kubo node. Then fetch, verify, and decrypt it through a public IPFS gateway with no kunai server. Passing means CID parity, record signing, encryption, and IPNS with user-held keys all work.
2. **IPNS under real conditions.** Measure how long outside resolution takes and how often it fails over a week of republishing. This decides whether IPNS is a headline feature or a best-effort extra.
3. **Server.** `kunai-server` with publish, raw fetch, unpin, block store, Kubo pinning, and the republisher. The CLI works end to end against it.
4. **WASM and passkeys.** Compile core to wasm32 and run publish from a test page. Test passkey PRF on Safari, Chrome, iOS, and Android, including restore on a second device.
5. **Web client.** Editor, pin page, verified panel, versions with diff, and “your pins”. This is where design time goes.
6. **Private pin extras.** Rotation, browser-only links, and secret scanning.
7. **Hardening.** Rate limits, denylist, cache rules, log scrubbing, backups, and a Docker Compose file for self-hosting.

**What would change the plan**

- **IPNS is unreliable from outside:** keep signing and publishing records, but describe the version chain as the guarantee.
- **`rust-ipns` does not build for wasm32:** write a small encoder in core. The record format is short and specified.
- **PRF fails on a major platform:** ship device keys plus seed export first and add passkeys per platform.

## Encoding rules

These are fixed so that the server, the CLI, and the browser produce identical bytes.

- **Signing:** a record is signed over its deterministic DAG-CBOR encoding with the `sig` field absent. The signature is then added, and the CID is computed over the signed record.
- **Key derivation:** HKDF-SHA256 with no salt, the info strings as written, 32 bytes out.
- **Signing keys:** the 32-byte HKDF output is used as the Ed25519 secret seed.
- **Pin ID:** the standard IPNS name form. CIDv1, `libp2p-key` codec, identity multihash of the protobuf-encoded public key, base36.
- **Encrypted values:** a 24-byte nonce followed by ciphertext and tag. This applies to content blocks, encrypted metadata, and wrapped keys.
- **Associated data for content:** the pin public key followed by the version number as 8 bytes, big-endian.
- **Associated data for wrapped keys:** the pin public key followed by the epoch as 8 bytes, big-endian.
- **Keys in URLs:** base64url without padding.
- **Publish and revoke bodies:** one DAG-CBOR map with a byte field for each block and record.
- **Associated data for repository blocks:** `kunai/v1/file` or `kunai/v1/tree`, the pin public key, and the epoch as 8 bytes, big-endian. Deterministic nonces as in [Repositories](#repositories).
- **Tree blocks, entries, chunk lists, names and entry order:** as in [Repositories](#repositories).
- **Git object IDs:** as in [Versions as git commits](#versions-as-git-commits).

Test vectors for each rule belong in `kunai-core` before any server code is written.

## Open decisions

Default visibility is decided: pins are private by default, with the key in the link. Five choices are still open, and the spec assumes the recommended option for each.

| Decision | Assumed here | Alternative |
| --- | --- | --- |
| Default visibility | Decided: private. Public is a deliberate choice | Not taken: public by default |
| Short aliases | Included, instance-local | Long links only, which keeps every link portable |
| Role of IPNS | Published for every pin, decided after milestone 2 | Drop it and rely on the signed version chain |
| Scanning private pins | Never in v1 | Scan on report only |
| License | Not chosen | A permissive license, or a copyleft one that covers hosted forks |
| Language detection | Simple guess, user can override | Ship a real detector in v1 |

**Checked before writing**

Kubo’s sweep provider, IPNS record lifetimes, and passkey PRF support were checked against current sources on the date above. Crate choices are from general knowledge and need a version check when the workspace is created.

- [Kubo releases](https://github.com/ipfs/kubo/releases)
- [IPNS concepts, IPFS docs](https://docs.ipfs.tech/concepts/ipns)
- [IPNS record spec](https://specs.ipfs.tech/ipns/ipns-record/)
- [Corbado PRF guide](https://www.corbado.com/blog/passkeys-prf-webauthn)
- [rust-ipns on docs.rs](https://docs.rs/crate/rust-ipns/latest)
