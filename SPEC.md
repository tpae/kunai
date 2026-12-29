# Kunai technical spec, protocol 2

Dec 22, 2026 · @Terence

## Summary

Kunai is a paste service where every pin is encrypted, immutable, signed by its author, and retrievable without kunai.

A pin is a piece of text (markdown, code, agent context) or a folder. Publishing a change creates a new version. Nothing is overwritten.

The promises kunai has to keep:

- **Only you hold the key.** Your pins are encrypted with a key only you hold. We can read one only while a share link for it exists, and only when that link is used.
- **It hasn’t changed.** A version’s ID is the hash of its signed record. Anyone who can open it can check the bytes.
- **Edits are visible.** Every version is signed by the pin’s key and linked to the one before it.
- **It outlives the server.** Ciphertext and signatures live on IPFS. Whoever holds a key can fetch, verify and decrypt them with no kunai server.
- **No account.** A pin is owned by a key the user holds. A passkey is optional.

There is one kind of pin and one kind of link. The API is the product. IPFS is the storage underneath it.

Protocol 2 replaces protocol 1 and does not read it: see [Schema versions](#schema-versions). What will be called v1, and what may change after that, is in [What v1 names](#what-v1-names).

## Scope

**Built**

- Editor as the homepage: write, paste or drop, then pin
- Every pin encrypted, with a key for each folder and file
- Share links the owner creates, lists and revokes, for a whole pin or one path
- Versions with history
- Raw fetch for agents with one `curl` of a share link
- Following a link: cheap checks for a change, held requests, and what tells an agent how (`/about`, `/agents.txt`)
- A CLI that publishes, shares, fetches, waits and verifies, the same as MCP tools, and a git remote helper
- A verified panel on every pin: signer, hash, history
- “Your pins” from a key in the browser, with optional passkey backup
- An account pin per key: the list of its pins, favorites, saved links and a profile, sealed
- Re-keying a path, so that keys kept from before open no later version
- Size cap, rate limits, denylist, and unpin

**Not built**

- View counts, public profile pages, likes, follows and discovery
- Running a pin's HTML
- AI moderation and spam detection
- An MCP server on the instance: `kunai mcp` runs on the user's machine (see [CLI and agents](#cli-and-agents))

**Reserved so later work needs no migration**

- An optional author signature slot on every version record, for profiles
- A schema version field on every signed record

## Architecture

Kunai is one Rust binary next to one Kubo node on a single box, with Cloudflare in front as cache and R2 as the block store.

*Diagram: One box runs the server and Kubo, with Cloudflare in front (architecture · 2 clients, 1 box, 2 backing services)*

Clients only speak HTTPS to Cloudflare: to the server for records and links, to the block address for blocks. Kubo is the only part that talks to the IPFS network. It holds no content; it tells that network where the ciphertext is.

This replaces the earlier Worker plus queue plus sidecar idea. Kubo needs a box anyway, so the server runs beside it and talks to Kubo over localhost. That removes two moving parts and makes self-hosting a single Compose file.

**Rust workspace**

| Crate | Role | Targets |
| --- | --- | --- |
| `kunai-core` | CIDs, signed records, encryption, key derivation, IPNS records, link parsing | native, wasm32 |
| `kunai-render` | Markdown and code to sanitized HTML | native, wasm32 |
| `kunai-server` | HTTP API, pages, storage, Kubo client, IPNS republisher, rate limits | native |
| `kunai-cli` | Publish, fetch, verify, history | native |
| `kunai-wasm`, `kunai-render-wasm`, `kunai-pick-wasm` | Thin `wasm-bindgen` wrappers for the browser, loaded when needed: core; render; what a folder leaves out (`kunai-core::pick` and the `.gitignore` matcher) | wasm32 |

One `kunai-core` is used by the server, the CLI, and the browser. Hash and signature parity is then a property of the build, not something three implementations have to agree on.

**Where Rust stops**

- **Editor and passkey calls are JavaScript.** The editor is a plain text area and WebAuthn is a browser API. Everything that touches bytes goes through WASM.
- **Kubo is Go.** Replacing it with a Rust libp2p node is possible later and is not worth the risk in v1.
- **No Rust frontend framework.** Pages are server-rendered HTML. That is lighter than shipping a WASM app.

**Crates**

| Need | Crate |
| --- | --- |
| HTTP server | `axum`, `tokio`, `tower` |
| Index database | SQLite through `rusqlite` |
| Block store (R2 or local disk) | `object_store` |
| Kubo RPC | `reqwest` |
| Signatures | `ed25519-dalek` |
| Encryption and key derivation | `chacha20poly1305`, `hkdf`, `sha2` |
| CIDs and records | `cid`, `multihash`, `serde_ipld_dagcbor` |
| IPNS records | An encoder of our own |
| Markdown, sanitizing, highlighting | `pulldown-cmark`, `ammonia`, a lexer of our own |
| HTML templates | `maud` |
| CLI | `clap` |

**Deployment**

- **Box:** 2 vCPU, 2 GB RAM, small SSD. Runs `kunai-server` and Kubo 0.39 or newer.
- **Kubo:** `server` profile, swarm port 4001 open on TCP and UDP, RPC and gateway bound to localhost, Bitswap off, the block address announced.
- **R2:** the block store, and the only copy of content. A public address with the CDN in front serves blocks (see [The block address](#the-block-address)).
- **Cloudflare:** proxies HTTP to the box and caches ciphertext blocks, scripts and styles. It never caches an answer to a share link. It never sees libp2p traffic.

A single box is a single point of failure for writes. The owner's reads survive an outage through IPFS; share links do not, because grants live on the box.

## Data model

A pin is encrypted content blocks, signed version records, and a signed head record that one IPNS record points to. The database only indexes them.

**Pin**

A pin is identified by the public key of its own Ed25519 keypair. The pin ID is that key encoded as an IPNS name (a `k51...` string). Each pin has its own key, so pins are unlinkable unless the author chooses to sign them with a profile.

A pin holds either a single text (a *single-file pin*) or a whole repository (a *repository pin*, see [Repositories](#repositories)). Each version of a repository pin is a snapshot of the whole tree.

Every pin is encrypted. No record, block, request or answer says whether a pin is “public” or “private”, because there is only one kind.

**Content block** (single-file pins)

- The text, sealed under the pin’s root key exactly as a file block of a repository is (see [Sealing](#sealing)).
- One raw IPFS block: CIDv1, `raw` codec, sha2-256, at most 1 MiB. The text is at most 1 MiB − 40 bytes.

**Version record**

A small DAG-CBOR block, deterministically encoded and signed by the pin key. Its CID is the ID of that version and never changes.

| Field | Meaning |
| --- | --- |
| `schema` | Record format version, `4` (see [Schema 4](#schema-4-the-v1-candidate)); `3` before, and `2` before [names](#history-as-a-graph) |
| `pin` | Pin public key |
| `n` | Arrival number, starting at 1 |
| `content` | CID of the content block of a single-file pin, else null |
| `tree` | CID of the root tree block of a repository, else null. Exactly one of `content` and `tree` is set |
| `origin` | Reserved: what version 1 was copied from. Only version 1 may set it. Verifiers accept and ignore it; instances refuse records that set it. Null |
| `parents` | The parents of a merge after the first, or null |
| `prev` | CID of the first parent's version record, or null |
| `created` | Unix time in seconds, set by the author |
| `enc` | `{alg, epoch, meta, own}`: the algorithm, the root key's epoch, the sealed metadata, and a sealed note only the owner can open |
| `author` | Optional profile public key and its signature. Unused |
| `after` | A Bitcoin block that existed before the version was made, `{height, hash}`; left out unless asked for (see [Made after a block](#made-after-a-block)) |
| `ext`, `crit` | Room for later additions (see [Rules for additions](#rules-for-additions)) |
| `sigs` | `[{alg, sig}]`: one Ed25519 signature by the pin key over all other fields. `sig`, the signature alone, before schema 4 |

**Metadata** (sealed into `enc.meta`)

| Field | Meaning |
| --- | --- |
| `title` | Title, or null |
| `mime` | `text/markdown` or `text/plain` for a single file; `inode/directory` for a repository |
| `lang` | Language hint for code, such as `rust`; null for prose and repositories |
| `git` | `{id, author, committer, headers, message}`: `id` is the 20-byte SHA-1 commit ID and always written. The other four are the raw bytes of the commit fields when the version came from git, or all null; then they are synthesized (see [Versions as git commits](#versions-as-git-commits)). `parents`, left out unless it is needed: the commit IDs of all parents, when one of them is a version under another epoch |
| `sources` | What this version was made with: a list of `{pin, version, content}`, at most 64 (see [Sources](#sources)). Left out when there are none |
| `forked` | What the pin is a fork of: `{pin, version}`, the same in every version (see [Forks](#forks)). Left out when it is none |

**Owner's note** (sealed into `enc.own`)

`{findings: [{n, path, line, kind}]}`: what the secret scan found when the pin was published, so that any client of the owner can warn again when a share link is made. A finding stays in later versions, because a link to the pin also reaches older versions; `n` is the version it was first found in. At most 20 are kept. The note never holds the secret itself. It is always present and padded, so its size does not say whether there are findings.

**IPNS record**

A standard IPNS record signed by the pin key. Its value is `/ipfs/<head record CID>`.

**Head record**

A small signed DAG-CBOR block that the IPNS record points to: `{schema, pin, seq, head, names, ext, crit, sigs}`. `seq` increases with every head record and is also the IPNS sequence number; `head` is the CID of the version the default branch points at; `names` holds every branch and tag (see [History as a graph](#history-as-a-graph)). It holds no keys.

**What verification means**

Given a pin ID, a client can check without any key:

1. The IPNS record is signed by the key in the pin ID.
2. It points to a head record, and through it a version record, both signed by the same key.
3. Following `prev` and `parents` walks the full history, each step signed.
4. Every block matches the CID that names it, from the version record down.

With the pin's root key it also opens the content and checks that `meta.git.id` is the git commit of the version’s files, whose parents are the commits of the versions it names as parents. A reader recomputes it whenever it has the data and rejects a mismatch. With the key of one path it checks what [Verifying with one path's key](#verifying-with-one-paths-key) says.

**Index database**

SQLite holds pins, versions, cached IPNS records, grants, passkey keychains, and the denylist. Pins, versions, and IPNS records can be rebuilt from the blocks. Grants, keychains, and the denylist are local to an instance. A lost grant is a dead link: the owner makes a new one.

### What v1 names

There are several numbers, and each counts something else. **v1 is the name of this set of them,** once it is frozen ([docs/v1-freeze.md](docs/v1-freeze.md)):

| Number | Counts | In v1 |
| --- | --- | --- |
| Protocol | What a client and an instance say to each other: addresses under `/api/v1`, bodies, commands, share links, and how keys are derived | 2 |
| Schema | The form of a signed record, in its `schema` | 4 is written; 2 and 3 are read |
| Schema of request bodies, commands and claims | | 2 |
| Layout of blocks | What is inside a file block or tree block, told by the labels of its seal | 4 is written; older ones are read |
| Text form of a seed | `kunai-seed-v1:` | 1 |

**After the freeze none of this changes.** An addition to a record or to sealed data goes into `ext`, or is an unknown key beside others that are sealed, which older readers ignore; it is named in `crit` if a reader has to understand it ([Rules for additions](#rules-for-additions)). A second kind of signature comes that way too. Every signed record and every block of v1 is read by every later kunai. A change that does not fit these rules is another protocol, under another name.

**Not part of v1:** the layout of the block store on an instance (`meta/layout`), the schema of its index, and the files in a user's configuration directory. They are each program's own, and are migrated.

### Schema versions

Every record and request body of this protocol says its `schema`: signed records 2, 3 or 4, all else 2. Every derivation, signature and associated-data string starts with `kunai/v2/`, and the ones added later with `kunai/v3/` or `kunai/v4/`. Protocol 1 (public pins, link keys) was never launched and is not read:

- A record or body with another `schema` is refused with `unsupported schema 1: made by an older kunai, which this one does not read`. Decoding looks at `schema` before anything else, so a protocol 1 record gets this message and not a parse error.
- The pin key derivation changed too, so one seed gives different pin IDs in protocol 1 and 2, and a protocol 2 record can never extend a protocol 1 pin.
- `kunai-server` refuses to start on a protocol 1 index and names the directory; `reindex` refuses a block store that holds protocol 1 records.
- The seed's text form (`kunai-seed-v1:…`) and the passkey keychain are unchanged: a seed stays valid, and its old pins do not come along.

## History as a graph

A pin is a git repository of one owner: versions with any number of parents, and names (branches, tags, any other ref) that point at them. A pin made before this is the same thing with one branch, `refs/heads/main`.

### Schema 3

| Record | Schema 2 | Schema 3 |
| --- | --- | --- |
| Version record | `n` is the place in a line; `prev` is version `n − 1`; `parents` is null | The same fields. `prev` is the first parent (null for a commit without one, whatever its `n`), `parents` the others in git's order, null when there are none; a parent may repeat, as git allows. `n` is an arrival number |
| Head record | `{schema, pin, seq, head, sig}` | Has `names` too |
| Grant | `body` is `{key, epoch, name, route}` | `body` has `follow` and `ref` too |

Everything signed under schema 2 stays valid and is read as it was; nothing is signed again. The first change to an old pin puts a schema 3 head on top of its schema 2 versions. After that an instance refuses a schema 2 head for the pin. Domains and derivations of schema 2 stay as they are, since the schema is inside what is signed; new ones begin with `kunai/v3/`. Request bodies, commands, claims, tree blocks and chunk lists have not changed and stay at schema 2.

### Schema 4, the v1 candidate

This is the last change of the format before outside review. What passes that review is frozen as v1. Clients write schema 4. Every record of schema 2 and 3 stays valid for ever, as it was signed: nothing is signed or sealed again, one pin may hold versions of all three, and a reader takes all three.

| | Schema 3 | Schema 4 |
| --- | --- | --- |
| Signature | `sig`, 64 bytes | `sigs`, a list of `{alg, sig}` |
| Additions | An unknown field refuses the record | `ext` and `crit`, in the clear and in sealed data |
| What a random nonce seals | Does not commit to its key | Commits to its key (see [Sealing](#sealing)) |
| Version record | | `after`; in its metadata `sources` and `forked` |
| Head record | | In `names.sealed`: `forked` and `proofs` |
| Grant | What it follows is sealed | `follows`, in the clear. In its sealed body `fork` and `forked` |

What an instance checks goes by the schema of each record. Blocks, trees, commands, claims and request bodies have not changed.

A kunai from before schema 4 does not open such a pin and shows nothing of it. It says `unsupported schema 4: made by a newer kunai` for each command that reads the pin, and does the same with a grant of schema 4 on an older pin. The first change that a newer client makes to a pin puts a schema 4 head on it, and links to it then need a newer kunai; `curl` and a browser at the instance go on as before. So instances are updated first, then clients.

#### Rules for additions

- **`ext`** is a map from names to any values. A reader ignores a name that it does not know. It is signed like the rest. A record without additions has no `ext`; an empty one is refused.
- **`crit`** is a list of names without repeats: what a reader has to understand. One that meets a name it does not know refuses the pin with `needs_newer_kunai` and says to update. It guesses nothing and shows no part of the pin. This kunai knows no name, so it refuses every `crit`.
- Any other field that is not known refuses the record, as before.
- **Sealed data has the same two rules:** an unknown key of metadata, a note, the names, or a grant's body is ignored, unless a `crit` beside it names it. What is unknown is not carried on by a client that writes the next head. An addition that has to survive that is named in `crit`.
- **Reserved names**, which nobody builds yet: `writers`, `moves`, `rc` ([docs/design-rotation.md](docs/design-rotation.md)). A record that uses one has it in `ext` and names it in `crit`; in `ext` alone it is malformed.
- **Reserved for `enc.alg`:** `none`, for a pin stored in the open. Unused: a reader refuses it with `needs_newer_kunai`.

#### Signatures

What is signed is the record without `sigs`, after the domain of its kind. `sigs` holds exactly one entry: `alg` `ed25519`, and the signature by the pin's key. **Every reader refuses a record with any other number of entries or another `alg`,** with the error `not_one_signature`: the CLI, the browser, an instance when it takes a record and when it rebuilds its index, and `fsck --read`, which reports it.

The entries are not under the signature. A reader that skipped one it does not know would accept the same signed record with an entry that a stranger added, under a second CID.

**A later kind of signature arrives through `crit`,** as an addition in `ext` that the Ed25519 signature covers, and never as an entry that older readers skip. A reader that does not know the name in `crit` says `needs_newer_kunai`, also when `sigs` is not what it expects.

#### Every field

Who reads what is sealed: **P**, whoever has the pin's root key, which is its owner and the holder of a link to the whole pin; **O**, the owner alone; **T**, whoever has the token of that link. The instance reads what a link opens only while it answers a request that brings the token. All that is clear can be read by anyone who can fetch the record: for a version and a head, whoever has its CID or the pin's ID; for a grant, the instance and whoever has the lookup ID.

| Record | Field | | Since | Who reads it |
| --- | --- | --- | --- | --- |
| Version | `schema`, `pin`, `n`, `content`, `tree`, `prev`, `created` | clear | 2 | anyone |
| | `origin` (reserved), `author` (reserved) | clear | 2 | anyone |
| | `parents` | clear | 2, used since 3 | anyone |
| | `after` `{height, hash}` | clear | 4 | anyone |
| | `ext`, `crit` | clear | 4 | anyone |
| | `sig` | clear | 2 and 3 only | anyone |
| | `sigs` | clear | 4 | anyone |
| | `enc.alg`, `enc.epoch` | clear | 2 | anyone |
| | `enc.meta`: `title`, `mime`, `lang`, `git` | sealed | 2 | P |
| | `enc.meta`: `sources`, `forked` | sealed | 4 | P |
| | `enc.own`: `findings`, `rekeyed` | sealed | 2 | O |
| Head | `schema`, `pin`, `seq`, `head` | clear | 2 | anyone |
| | `names.replaces`, `.last`, `.epoch`, `.refs` (handles), `.kept` | clear | 3 | anyone |
| | `names.sealed`: `default`, `refs` (names, git IDs, tag objects) | sealed | 3 | P |
| | `names.sealed`: `forked`, `proofs` | sealed | 4 | P |
| | `names.own`: `rekeyed`, `plain` | sealed | 3 | O |
| | `ext`, `crit`, `sigs` | clear | 4 | anyone |
| | `sig` | clear | 2 and 3 only | anyone |
| Grant | `schema`, `origin`, `pin`, `lookup`, `version`, `expires`, `window`, `created` | clear | 2 | instance, T |
| | `follows` (a handle) | clear | 4 | instance, T |
| | `body`: `key`, `epoch`, `name`, `route` | sealed | 2 | T |
| | `body`: `follow`, `ref` | sealed | 3 | T |
| | `body`: `fork`, `forked` | sealed | 4 | T |
| | `own`: `path`, `label` | sealed | 2 | O |
| | `own`: `follows` (a name) | sealed | 3 | O |
| | `own`: `fork` | sealed | 4 | O |
| | `ext`, `crit`, `sigs` | clear | 4 | instance, T |
| | `sig` | clear | 2 and 3 only | instance, T |

No field, clear or sealed, holds a share link or a token.

### Layout 4

**Layout 4** changes blocks and no signed record. What is inside a file block or a tree block may be [compressed](#compression), and a large file is a [piece list](#cutting) in place of a chunk list. Blocks carry no schema number; the layout is in the labels, which begin with `kunai/v4/`. Clients write layout 4; every block of an older layout stays valid for ever and is read as it is. Nothing is sealed again for the change: a file that did not change, at a path that did not change, keeps the blocks it has, and a file that changed is written in the new layout. A kunai from before layout 4 cannot open such a block and says that it cannot decrypt it.

**Numbers.** `n` counts versions in the order they arrived at the pin, over all branches. Every parent has a lower number than its child. Nothing follows from two numbers being next to each other. A number is never given twice, also after its version was pruned. An address with a number keeps naming the same version for ever.

### The head record's names

`names` is `{replaces, last, epoch, refs, kept, sealed, own}`:

| Field | Meaning |
| --- | --- |
| `replaces` | CID of the head record this one replaces, null for the first. An instance takes a head only if it replaces the current one: this is what makes two writers take turns |
| `last` | The highest number given so far |
| `epoch` | The epoch of the pin's root key that new versions use, and under which `sealed` is sealed |
| `refs` | `[[handle, version CID], …]`, one for each name, in order of the handles |
| `kept` | CIDs of versions that no name reaches and that nothing in this list follows from: the tips of what force pushes, deletions and unfinished pushes left. Everything they reach is kept too |
| `sealed` | `{default, refs, forked, proofs}` sealed under the names key (HKDF of the root key, info `kunai/v3/names`), associated data `kunai/v3/names` ‖ pin, random nonce, padded to a multiple of 512 bytes |
| `own` | `{rekeyed}` sealed under the owner's key, associated data `kunai/v3/names-own` ‖ pin, padded the same way |

- `sealed.default` is the full name of the default branch, or null. `sealed.refs` is one entry for each name in order of its bytes: `{name, id, tags, what}`. `name` is the full ref name (`refs/heads/dev`), `id` the object ID git has for the ref, `tags` the raw tag objects from the ref to the commit, the outermost first, and `what` is null. A ref that leads to a tree or a blob and not to a commit has `what` = `tree` or `blob`; its version is one made for it, holding that tree, or one file `blob`.
- **A name's handle** is the first 16 bytes of HKDF of the root key with info `kunai/v3/ref/<name>`. Nobody without the root key can guess a name from it or test a guess.
- `head` is the version the default branch points at. When `head` is the version of no entry of `refs`, the pin has no default branch: it holds an unfinished first push, or no name at all. It then names some version of the pin, so that the field is never empty.
- **A head record is at most 1 MiB**; other records stay at 64 KiB. That is room for about 8,000 names, or about 900 tags each signed with a 1 KB message. More is refused by the client with that reason.

**What the server learns:** how many names there are, which version each points at, that two heads have the same name (by its handle), and which versions are left over. Not a name, not which are branches or tags, and not which is a tag object. It cannot move a name: `refs` and `sealed` are signed by the pin's key.

**What every reader checks:** the pin's signature on the head; that `seq` equals the IPNS record's; that `refs` is ordered and has no handle twice; with the root key, that the names and the handles are the same set, that `default` is one of them and points at `head`, that every tag object hashes to the ID before it and every version's commit is the ID at the end of the chain. The rollback check is as before: a `seq` lower than one seen is refused.

**The holder of one path's key** cannot derive a handle, since handles come from the root key, and cannot open `sealed`. The link's grant carries the one handle it follows (`follow`), and that name (`ref`), sealed under the token. The reader finds the handle in the signed `refs` and takes the version beside it. It sees the other handles, which say nothing. A link that follows the default branch has neither: `head` is in the clear.

### Moving names

A publish carries any number of versions, zero included, one head record and one IPNS record, and is taken as a whole or not at all. So one signed request creates versions and moves, makes and deletes names.

The instance checks: each version's signature and shape; that the numbers continue from the pin's last one without a gap; that each parent is a version of this pin, or an earlier one of the request, with a lower number and not pruned; the trees; that `replaces` is the current head record and `seq` is higher; that `last` is the last number; that every version in `refs` and `kept`, and `head`, is a version of the pin; and the plan's `names_per_pin` and `versions_per_pin`.

**Two writers.** The one that comes second gets 409 with the current head. The client reads that head, and applies its own changes to the new names: each change says "name X goes from A to B". When X still is A, it is applied, the versions get the next free numbers and are signed again (no block is built or sent again), and the publish is sent again. When X is no longer A, the change is refused as git would: "fetch first". When the re-keyed paths changed in between, the trees are built again first (see below).

**Nothing is removed by moving a name.** Before a client moves or deletes a name in a way that leaves its old version out of reach, it puts that version in `kept`. Removing versions is only done by:

- **unpin of a version**, as before: its content goes and its record stays;
- **prune**: `kunai prune <pin>` lists the versions that no name reaches, and on confirmation publishes a head without them in `kept` and sends `POST /api/v1/prune` with `PruneBody {schema, command, versions}`, a command (op `prune`, `target` = the CID of the list) signed by the pin's key. The instance refuses the whole request if a name or `kept` reaches one of them. A pruned version loses its content, its record and the share links that name it. The signed `last` of the head record keeps its number from being given again.

**A removed version at the tip** (unpinned by its owner) is skipped as before: readers show the nearest first parent whose content is stored. A push onto that version is a move of the branch like any other, and commit IDs are never changed.

**Storage.** The pin holds, and is charged for, everything reachable from `refs` and `kept`. `reindex` finds all of it from the signed head alone.

**Announced to IPFS:** the head record, and the version record and root tree of each version in `refs`. Not older versions, and not what is only `kept`. A node that found a tip asks the same provider for the tip's `prev` and `parents`, over HTTPS (see [Finding a pin](#finding-a-pin-on-the-ipfs-network)), and so walks the history.

### Re-keying with several branches

Re-keyed paths belong to the pin and not to a branch: `names.epoch` is the epoch of the root, and `names.own.rekeyed` the epoch of every path that is not 0. (For a pin whose head is of schema 2 they are read from its latest version, as before.)

- Every client that builds a version, on whatever branch, first raises the tree it starts from: the root to `names.epoch`, and each path of the list that the tree has and whose epoch is lower. Everything below a raised path is sealed again, with epoch 0 below it. So the first commit on each branch after a re-key uploads that path once more, unless another branch already holds the same bytes there: sealing is deterministic.
- An old key therefore opens no version made afterwards on any branch. It still opens the versions made before, and a name can still point at one.
- Re-keying a path drops the entries below it from the list. Re-keying the whole pin empties the list, ends every link, and gives the names new handles.
- A re-key and a push at the same time: one of them gets the 409. A push that finds a changed list builds its trees again before it is sent.

- **A branch that did not move keeps its tip**, which is under the older keys. Its next commit raises it. Before such a branch becomes the default branch or a share link follows it, the client publishes its files once more on it, under the current keys, as the re-key does for the default branch: that is one more commit on the branch, made by kunai.
- **Git's view of a link made after a re-key.** The link opens no version from before. A version with a parent under another epoch therefore has that parent's commit ID in `meta.git.parents`, so that its own ID can be checked, and `git clone` through the link is shallow there. An owner's clone has everything.

### Limits

Plans have `names_per_pin` and `versions_per_pin` beside the others. Every name counts, also one outside `refs/heads` and `refs/tags`. Live and unreachable versions count, pruned ones do not. `KUNAI_MAX_VERSIONS` stays as the instance's own ceiling.

## Repositories

A repository pin's version names a root **tree block**. Every directory is one DAG-CBOR tree block (or, when very large, a few; see parts below). Files are raw blocks, chunked over one block. Everything is content-addressed. A file that did not change, at a path that did not change, has the same blocks in every version and is stored once. There is no cap on the number of files or on total size; the only fixed size is the 1 MiB block.

**Tree block**

| Field | Meaning |
| --- | --- |
| `links` | The children's CIDs, as real IPLD links, in the clear, so an instance can store, count and collect blocks without reading them |
| `tags` | One byte string of 8 bytes per link, in the same order: each child's tag (see [Node keys](#node-keys)), or 8 zero bytes for a `part`. In the clear |
| `sealed` | The DAG-CBOR list of entries, one per link in the same order, sealed under the directory's key |

**Entry** (only ever inside `sealed`)

| Field | Meaning |
| --- | --- |
| `name` | One path segment (rules below) |
| `kind` | `file`, `chunked`, `dir`, `symlink`, `gitlink` or `part` |
| `size` | Bytes of a file or symlink target; for `dir` and `part`, the sum of the sizes beneath; 0 for `gitlink` |
| `exec` | The executable bit; only files may set it |
| `git` | The git object ID of the child (blob, tree or commit), 20 bytes. 20 zero bytes for a `part` and for nothing else |
| `epoch` | The epoch of the child's key: 0 unless the path was re-keyed. For a `part`, 0 |
| `mode` | Left out, except where an old tool wrote another git mode than the one in the table below: `040000` for a `dir`, `100664` for a file without `exec`. Clients older than this field do not open a tree with such an entry |

**Kinds** and the block a link names:

| Kind | Link | Git mode |
| --- | --- | --- |
| `file` | One raw block with the whole file: size at most one chunk | `100644`, or `100755` with `exec` |
| `chunked` | A piece list, or before layout 4 a chunk list (dag-cbor) | `100644` / `100755` |
| `dir` | A tree block | `40000` (printed as `040000` by `git ls-tree`) |
| `symlink` | One raw block holding the target: 1 byte to one chunk, no NUL | `120000` |
| `gitlink` | A submodule: one raw block holding the 20 bytes of the commit ID, sealed like a file's. kunai keeps the pointer and never asks for the other repository. (Before schema 3 this kind was reserved, to be linked by an identity CID of the commit; no client ever wrote one, and that would have shown the ID in the clear) | `160000` |
| `part` | A tree block holding a run of a large directory's entries, sealed under the directory's own key | none |

**Chunks** (before layout 4; read for ever, no longer written). The chunk size is 1 MiB − 40 bytes (1,048,536), so that a sealed chunk is one block. A file of at most one chunk is `file`; a larger one is `chunked`. A chunk-list block is `{chunks: [CID], size}`, where `size` is the plaintext bytes beneath it. A list over n ≤ 16384 leaves links the n raw chunks in order; over more, its links are lower chunk lists, each a full subtree of 16384^(h−1) leaves except the last, where h is the least height with 16384^h ≥ n. All chunks are full except the last. The shape follows from the size, so a reader checks it and finds the chunks of any byte range by arithmetic. `size` is in the clear; it says no more than the chunks' own sizes do.

<a id="pieces"></a>**Pieces** (layout 4). A file of more than 1,048,536 bytes is cut into pieces of at most that many. A **piece list** is the DAG-CBOR block `{pieces: [CID], sealed}`, with 1 to 16,384 links: all to pieces (raw blocks), or all to lower piece lists. Every list but the last under one parent is full, a file has at least two pieces, and there are at most two levels of lists over the pieces' own. `sealed` is, under the file's sealing key, `{cut, sizes}`: how the file was cut (`"fixed"`: every 1,048,536 bytes; `"keyed"`: by content, see [Cutting](#cutting)) and the plaintext bytes beneath each link, 8 bytes big-endian each. A list has no size in the clear, because pieces may be compressed and their sizes would then tell how well. Readers find the pieces of a range from `sizes` and check each piece against its own; they accept any cut whose pieces hold 1 to 1,048,536 bytes.

**Names.** A name is 1 to 255 bytes of UTF-8 in Unicode NFC, with no `/` or NUL, and is not `.`, `..` or `.git` in any case. Names in one directory are unique ignoring case (Unicode lowercase). Clients normalize file-system names to NFC before building.

**Entry order (frozen).** Entries are in strictly increasing order of the bytes of their UTF-8 names. Git's own order is applied only when computing a git tree ID.

**Large directories.** A directory whose tree block would exceed 1 MiB is split into `part` entries under an index block (recursively, if the index itself is too large). A block holds only parts or no parts. A part is named by the first name in its block, its size is the sum of its entries, its git ID is zero. Verifiers accept any split whose parts are in order and named by their first entry. Builders split at content-defined points: after a name whose SHA-256 begins with a zero byte and then a byte below 64, or before an entry that would take the part over 768 KiB of encoded entries, links and tags. Adding a name therefore rewrites one or two parts, not the directory.

**Single-file pins as trees.** A single-file pin is, for git and for tree views, a tree holding one file named `pin.<ext>` with mode `100644`. The extension is frozen by language: markdown `md`, text `txt`, rust `rs`, python `py`, javascript `js`, typescript `ts`, go `go`, json `json`, yaml `yaml`, toml `toml`, shell `sh`, html `html`, css `css`, sql `sql`, diff `diff`, c `c`, cpp `cpp`, java `java`, ruby `rb`; anything else `txt`. The language is `markdown` when `mime` is `text/markdown`, else `lang`, else `text`.

### Node keys

Every directory and every file has its own 32-byte **node key**. The key of a directory gives the key of everything below it, and nothing else.

| Value | Derivation (HKDF-SHA256, no salt, 32 bytes out) |
| --- | --- |
| Root key of a pin | from the seed: info `kunai/v2/enc/<index>/<epoch>` |
| Key of a child | from its directory's key: info `kunai/v2/node/<epoch>/<name>`, with the epoch in decimal and the name's UTF-8 bytes |
| Sealing key of a node | from its key: info `kunai/v2/seal` |
| Tag of a node | from its key: the first 8 bytes of info `kunai/v2/tag` |
| Metadata key | from the root key: info `kunai/v2/meta` |
| Cutting table of a file (layout 4) | from its key: info `kunai/v4/cut/table`, 2,048 bytes out |
| Cutting key of a file (layout 4) | from its key: info `kunai/v4/cut/key` |

- HKDF is one-way, so a key says nothing about its parent, and two children's keys are independent. A directory's key does not reveal the directory's own name.
- Keys depend on the path and the epochs along it, not on contents or the version. So an unchanged file at an unchanged path keeps its blocks, and a key for a path keeps working in later versions.
- Renaming or moving a directory changes the keys of everything under it, so its blocks are sealed again. Equal files at different paths have different blocks. That is the price of a key per path (measured in [docs/performance.md](docs/performance.md)).
- The metadata key is separate from the root's sealing key, and only the root key gives it: a key for one path opens no title and no commit message.

### Sealing

Everything is sealed with XChaCha20-Poly1305; a sealed value is a 24-byte nonce, then ciphertext and tag.

| What | Key | Associated data | Nonce |
| --- | --- | --- | --- |
| File block, chunk, content block of a single-file pin | the node's sealing key | `kunai/v2/file` ‖ pin public key | deterministic |
| Symlink target | the node's sealing key | `kunai/v2/symlink` ‖ pin | deterministic |
| A submodule's commit ID | the node's sealing key | `kunai/v3/gitlink` ‖ pin | deterministic |
| Entries of a tree block | the directory's sealing key | `kunai/v2/tree` ‖ pin | deterministic |
| The same, compressed (layout 4) | the node's sealing key | `kunai/v4/file` ‖ pin | deterministic |
| Entries of a tree block, compressed (layout 4) | the directory's sealing key | `kunai/v4/tree` ‖ pin | deterministic |
| `sealed` of a piece list (layout 4) | the file's sealing key | `kunai/v4/pieces` ‖ pin | deterministic |
| The block of a [timestamp's proof](#where-a-proof-is) (schema 4) | the root's sealing key | `kunai/v4/proof` ‖ pin | deterministic |
| `enc.meta` | the metadata key | `kunai/v2/meta` ‖ pin ‖ `n` (u64 BE) | random |
| `enc.own` | the owner's key | `kunai/v2/own` ‖ pin ‖ `n` (u64 BE) | random |
| A head's `names.sealed` and `names.own` | see [The head record's names](#the-head-records-names) | | random |
| A grant's `body` and `own` | see [Share links](#share-links) | | random |

**What a random nonce seals commits to its key** in a record of schema 4. The key above is not used as it is. With `HKDF-SHA256(key, info = kunai/v4/commit ‖ nonce ‖ associated data)`, 64 bytes, the first 32 are the commitment `C` and the last 32 the key that XChaCha20-Poly1305 seals under, with the same nonce and associated data. The value is nonce (24) ‖ `C` (32) ‖ ciphertext and tag. A reader computes both again, compares `C` in constant time, and only then opens. A value that opens under two keys, to two texts, would need a collision of SHA-256. In records of schema 2 and 3 the value is nonce ‖ ciphertext and tag, under the key itself, and is still read so: the schema, which is signed, says which. Why this and not another way: [docs/crypto-review-brief.md](docs/crypto-review-brief.md), section 10.

The deterministic nonce is the first 24 bytes of HMAC-SHA256(nonce key, AD ‖ plaintext), where the nonce key is HMAC-SHA256(sealing key, `kunai/v2/nonce-key`). Equal plaintexts at one path under one epoch therefore have equal blocks; nothing else repeats a nonce. A reader computes the nonce again from what it opened and refuses a block that has another: the cipher does not commit to its key, and without this check an owner could make one block that opens to different texts under two keys. The associated data holds no version number, so an unchanged file keeps its block; hash links from the signed record fix where each block sits.

**What ciphertext shows.** Anyone who can fetch a pin's blocks sees the shape of its tree: how many entries each directory has, the sealed sizes, and, from links and tags, which entries stayed the same from one version to the next. It shows no name, git ID, mode, title or byte of content.

### Compression

(Layout 4.) The text of a file block and the entries of a tree block are compressed before they are sealed, each block on its own.

- **Form.** The sealed plaintext is the byte 1, then one zstd frame (RFC 8878): level 9, window as zstd chooses it for the size, content size in the frame, no checksum, no dictionary ID, with [`zstd-1.dict`](crates/kunai-core/src/words/zstd-1.dict) as its raw-content dictionary. It is sealed under the `kunai/v4/…` label of its kind.
- **Only when smaller.** If the form is not smaller than the text, the text itself is sealed under its `kunai/v2/…` label, exactly as before layout 4. A block that does not compress is therefore the same block in both layouts. A text of 262,144 bytes or more is tried first at level 1, without the dictionary: if that frame and the byte 1 are not smaller than the text, the text is sealed as it is and level 9 is not asked. This saves large files that are compressed already most of the work, and decides which block comes out, so it is part of the rule.
- **Which it is** follows from the label that opens it. Labels are authenticated and not visible, so nobody without the key can tell. Who knows the size of the text, from the entry or the list of pieces, need not try: a block of that size plus 40 bytes is not compressed, and is opened under `v2` only, as a compressed one is shorter. Otherwise a reader tries `v4` first. A link, a submodule's commit, `enc.meta`, `enc.own` and grants are never compressed.
- **Reading.** Exactly one frame, whose stated size is at most 1 MiB and is what comes out, and nothing after it. A reader refuses all else, so one block opens to at most 1 MiB. A byte range opens only the blocks that hold it.
- **The cap** of 1,048,536 bytes stays one on the plaintext of a block. A directory is split by the size of its entries before compression, so where parts begin does not depend on how well they compress.
- **The same input gives the same block** on every machine and release: zstd 1.6.0 at a pinned version and one level, single-threaded, with a dictionary that is part of this protocol. `vectors/v4.json` fixes what comes out, native and as WebAssembly. A reader does not need any of this: it accepts every valid frame. If a later kunai compressed differently, all data would stay readable, but whoever seals an unchanged file again would get another block. `kunai update` and `git push` do not: they compare git IDs and keep the entry, block and all, of what did not change. What seals everything again would upload it again: a re-key, which does so anyway; a cut upload that a newer kunai goes on with; and a builder that does not look at the version before. That is why another version, level or dictionary needs a decision, new vectors and a new form byte.
- **The switch.** The owner's note has `plain: true` when the owner turned compression off for the pin (`kunai publish --no-compress`, `kunai compression <pin> off`). Blocks are then sealed as before layout 4. It counts for new blocks only. Every client of the owner reads it before it builds a version. An account pin is never compressed, since its texts are padded to hide their sizes.

What sizes tell when content is compressed is in [the threat model](docs/threat-model.md#compression).

### Cutting

(Layout 4.) A file of more than 1,048,536 bytes is cut where its content says, as seen through a secret of its own key, so that an insertion changes only the pieces near it and the sizes of the pieces are no fingerprint of a known file.

1. The cutting table gives 256 values T of 64 bits (little-endian). Over the file runs h ← 2h + T[byte] mod 2⁶⁴, from 0, so h depends on the last 64 bytes. (It has no value from before the start of the file.)
2. After each byte where the top 8 bits of h are zero, at position p (the bytes so far), there is a **mark**. HChaCha20 with the cutting key and the 16-byte input h (little-endian) ‖ 0⁸ gives 32 bytes: the first 8, little-endian, are the mark's rank; the next 4, little-endian, modulo 262,144, are added to p and give the mark's place.
3. From the start s of a piece: if at most 1,048,536 bytes are left, they are the last piece. Otherwise the piece ends at the place of the mark with the lowest rank (of equal ranks the first place) in (s + 524,288, s + 1,048,536], or at s + 1,048,536 if there is none.

Pieces are 768 KiB on average. The distance in step 2 hides where the marks are: without it, each cut would tell whoever knows the file an equation about the table. Two paths, or two epochs, cut the same file at different places. Re-keying keeps the pieces as they are cut, so the first change of a large file after a re-key uploads it whole, once. A file that is stored with chunks stays so until it changes.

### Verifying a path

Given a version record and the pin's root key, a reader verifies any one path with only the blocks on that path:

1. Each tree block's hash matches the link that named it; it decodes as canonical DAG-CBOR with no unknown fields; its entries open under the directory's key.
2. Each block's entries follow the rules: one per link, valid and ordered names, unique ignoring case, link codec matching the kind, `exec` only on files, and each tag equal to the one derived from the entry's name and epoch.
3. Each directory on the path has the git tree ID and size its parent's entry claims (a split directory reads its parts for this). The root's tree ID gives the commit, checked against `meta.git.id` when the previous record is available.
4. A file's pieces (or chunks) match their hashes, have the sizes their lists state, and together hash to the entry's blob ID. A byte range checks the hashes of the chunks it reads.

### Verifying with one path's key

A share link for one path carries that path's key, its last name, and its **route**: the tags of the nodes from below the root down to the path, one per level. The holder of these and nothing else checks that the subtree belongs to the signed version:

1. The pin ID's key signed the IPNS record, the head record and the version record, as always.
2. The root tree block matches the CID in the version record. Exactly one of its links has the route's first tag; that link names the next block, whose hash is checked, and so on down the route. A directory split into parts (an index's tags are zero) is searched part by part.
3. The last tag of the route is the tag of the key the holder has, and the block it leads to opens under that key. Only the owner could have sealed it so, for this pin.
4. Everything below is verified as in [Verifying a path](#verifying-a-path), from this block as the root.

The holder learns no name above or beside the path. Of the blocks above, it sees what anyone who fetches ciphertext sees: how many siblings there are. It cannot check the version's git commit, which covers names it may not know, and clients say so.

A path that no longer exists in the latest version has no such tag, and the link answers as if it did not exist.

### Re-keying a path

A key that somebody kept opens later versions too, because a path keeps its key. Re-keying a path ends that: from the next version on, the old key opens nothing new. Each entry has an `epoch`, and the root's is `enc.epoch`:

1. The client raises the epoch in that path's entry (or `enc.epoch` for the whole pin) and seals everything below it again, under the keys that follow. Everything beside the path keeps its blocks. The names, contents and git IDs do not change, so the new version has the tree of the one before.
2. Keys taken from before open nothing sealed after. **Versions already published stay readable with the old key**, for whoever has their blocks; only unpinning them takes them off the instance.
3. A grant for a directory above the path keeps working, since its holder finds the new epoch in the entry. For the same reason somebody who kept the key of a directory above is not locked out: re-key that directory, or the whole pin.
4. Share links at or below the path are ended. The owner's client keeps no tokens, so it cannot wrap the new key for them; the owner makes new ones.

**Order of steps.** (1) Read what is under the path, seal it under the new keys and stage the blocks. (2) Revoke every grant at or below the path. (3) Publish the version. A client that stops before (2) has changed nothing; one that stops between (2) and (3) has ended links and not yet locked anyone out, and says so when it can. Running the command again finishes: sealing is deterministic, so the new blocks are the same and those already staged are not sent twice. The publish itself is one transaction.

**An epoch is never used twice at a path.** An entry's epoch goes with the entry when a path is deleted, and a path made again would start at 0, where an old key opens it. So the owner's note of every version (`enc.own`) has, beside `findings`, a list `rekeyed` of `{path, epoch}`: the epoch a path starts at when it does not exist. Since schema 3 the list is in the head record's `names.own`, for all branches together (see [Re-keying with several branches](#re-keying-with-several-branches)). Re-keying a path drops the entries below it, whose keys changed with it; re-keying the whole pin empties the list. At most 200 paths are remembered; after that a client asks to re-key a folder above.

Re-keying costs the upload of everything under the path, and the instance stores it twice until older versions are unpinned. A pin that is a single file is re-keyed whole.

### Versions as git commits

Every version is also a git commit, computed by pure functions in `kunai-core::git`:

- **Blob ID:** SHA-1 of `blob <size>\0` followed by the bytes; for chunked files, streamed over the chunks.
- **Tree ID:** SHA-1 of `tree <len>\0` followed, for each entry in git order (bytewise by name, a directory compared as if its name ended in `/`), by `<mode> <name>\0<20-byte id>`.
- **Commit ID:** SHA-1 of `commit <len>\0` followed by `tree <hex>\n`, `parent <hex>\n` for the `git.id` of each parent, `prev` first, `author <author>\n`, `committer <committer>\n`, the `headers` bytes, `\n`, and the `message` bytes.
- **Synthesized fields** (when `meta.git` has them null): author and committer are `kunai <PIN@kunai> CREATED +0000`, with PIN the pin ID and CREATED the record's `created` in decimal; headers are empty; the message is the title followed by `\n`, or `kunai\n` when the title is null or empty.

A builder computes IDs only along changed paths: each entry records its child's ID, so an unchanged subtree is never rehashed.

### Uploading a repository

A repository version is uploaded in two steps, so no request carries more than a few MiB and an interrupted upload resumes.

1. **Ask.** `POST /api/v1/have` with a signed command (op `have`, `target` = the dag-cbor CID of the list of CIDs asked) and up to 10,000 CIDs. The answer lists which of them the pin holds (`held`, as part of a published version) and which it has staged (`staged`). It says nothing about other pins. A client asks top-down: the root first, then the links of every block that is not held. A held block's whole subtree is on the instance; a staged block's may not be, so the walk continues below it. The questions follow the changed paths, not the size of the repository.
2. **Stage.** `POST /api/v1/stage` with a signed command (op `stage`, `target` = the CID of the list of CIDs in the request), the CIDs, and the blocks in the same order: at most 64 blocks and 16 MiB + 64 KiB per request. Each block must hash to its CID (raw or dag-cbor, SHA-256) and be at most 1 MiB. Staged bytes count against the pin's upload budget (its plan) and the client address's. A staged block waits for its publish for a day (`KUNAI_STAGED_TTL_SECS`) and is then deleted unless something holds it. A pin may have at most its plan's `bytes_per_version` staged at once, and at most four blocks for every file its plan allows, plus one per MiB, plus 1,024.

   Many blocks go in one request with `POST /api/v1/stage/car`: the same signed command, in base64url, in the `kunai-command` header, and a CARv1 stream as the body. It is ciphertext, so no `Content-Encoding` is taken (415). The stream's header (`roots`) lists the CID of every block in it, in order, and the command's `target` is the CID of that list, so the signature is checked before any block is read. At most 10,000 blocks and 128 MiB. Each block must be the next one of the list and hash to its CID. Budgets and caps are those of `stage`. Blocks are stored in groups of up to 512 (or 16 MiB), so a stream that breaks off keeps the groups it finished and the next `have` reports them. The request must have a `Content-Length` (411 without). The server holds it, and the version's totals in the optional header `Kunai-Upload: files=<n>; bytes=<n>; largest=<n>`, against the plan before it reads the body; it checks the bytes again as they arrive, group by group. Blocks waiting for a publish may not exceed what one version may hold, nor what is left of the pin's and the account's stored bytes. All streams share one amount of memory (`KUNAI_UPLOAD_BUFFER_MIB`). The answer of `usage` offers it: `transfer: {stage_car_blocks, stage_car_bytes, batch_versions}`.
3. **Publish.** `POST /api/v1/publish` with the version record (whose `tree` is the root), the head record and the IPNS record, and no content. Several versions of one pin go in one request: see Batch publish.

Every command is a `Command` record (schema, op, origin, pin, target, ts, sig), signed by the pin key with the same domain, bound to the instance origin and accepted within five minutes of the server's clock. Encodings: `StageBody {schema, command, cids, blocks}` and `HaveBody {schema, command, cids}`, strict DAG-CBOR; see the `staging` test vectors.

**Checks at publish.** The server walks from the root and opens only blocks the pin does not already hold with known stats:

- Every block reached must be held by the pin or staged by it. Anything else is refused as `missing_block`, worded the same whether or not another pin has the block.
- Every new block is well formed: a tree block or a chunk list, canonical, within the block cap.
- The server cannot open a tree block, so it checks what it can see: a tree block has one tag per link; the chunks of an old file are full blocks but the last and add up to the `size` of its list; a piece list has the shape [Pieces](#cutting) allows. Files are counted as file blocks and chunk lists under tree blocks; bytes are what is stored: a sealed block's size less its 40 bytes of nonce and tag. For a compressed file that is less than its text, and the plan's `file_size` and `bytes_per_version` count it so; the server does not learn the other number. Names, git IDs and the version's commit are the readers' to check, and every client does (see [Verifying a path](#verifying-a-path)).
- The version's files, bytes and largest file, and the pin's stored bytes after it, are checked against the plan.

For each checked block the server records what it adds up to (kind; files, bytes and largest file below it), so a later version is checked without reading its unchanged parts. A chunk list must have the one shape its `size` allows (see Chunks): the right number of links, all to chunks or all to lists, each list below of the size its place gives it. So a file of any size is checked from its lists and the sizes of its blocks, and no chunk or piece is read.

### Storing a repository

The index keeps one row per block per pin (`held`) with a count of what keeps the block inside that pin:

- one for each live version whose content or root tree it is;
- one for each link to it from another block the pin holds (a tree block's links, a chunk list's chunks), counted with repeats;
- one for a version record (kept until the whole pin is unpinned, so the history stays walkable) or the current head record.

Publishing a version adds rows for its new blocks, one count on each link of a new block, and one on the root: the writes follow the change. Unpinning a version takes one count off its root; a block whose count reaches zero takes one off each of its links, and so on down. A block is deleted from the block store once no pin holds or stages it; Kubo never has one, but for records and root trees (see Kubo follows). This release work is queued in the index and runs in bounded steps, for up to 20 seconds before the unpin answers and any rest in the background, so it survives a restart. A block shared by two pins, or by two versions of one pin, stays while either uses it. The head record a publish replaces is refused as soon as the publish answers and deleted in the background, within a minute.

After the publish has answered, Kubo gets the head record and the record and root tree of each version a name points at, each pinned directly. It gets no other block of the repository. When no name points at a version any more, or it is unpinned, its blocks leave Kubo.

## The git bridge

`git-remote-kunai` is a git remote helper, installed by the same command as the CLI: with it on `PATH`, plain git clones, fetches and pushes pins. It is a client like the CLI: it reads through `kunai-core`'s verified reader and never sends a token, a key or the seed in any request.

**URLs.**

| Remote address | Meaning |
| --- | --- |
| `kunai://<host>[:<port>]/<pin id>` | The owner's pin. The seed (`KUNAI_SEED` or the key file) opens it, and pushes sign with it. Without the seed it is refused with a pointer to share links |
| `kunai://<host>[:<port>]/s/<token>`, `kunai::https://<host>/s/<token>` | A share link, read-only. The helper sends only the lookup ID (see [Reading without the server seeing the token](#reading-without-the-server-seeing-the-token)). A push is refused |

`kunai://` reads from `https://<host>`, or `http://` for a loopback host (`localhost`, `127.0.0.1`, `[::1]`); `kunai::<url>` names the instance's URL directly. git stores the remote's address in `.git/config`, so a clone by share link keeps the token there, readable by whoever can read the repository's files; a later fetch asks for the grant again and fails once it has ended. A link that covers one path is refused, because a git commit covers the whole pin: `kunai get <link> -o <dir>` writes such a folder. A link that names one version clones the history up to it. With `KUNAI_GATEWAY=<url>`, blocks and IPNS records are read from that IPFS trustless gateway instead of the instance; the grant still comes from the instance, and so does every push.

**Mapping.** Every git object the helper writes is computed from verified kunai data, and the result is the same object ID that `kunai-core::git` assigns (see [Versions as git commits](#versions-as-git-commits)):

| kunai | git object |
| --- | --- |
| `file` or `chunked` entry | blob of the file's bytes; mode `100644`, or `100755` with `exec` |
| `symlink` entry | blob of the target's bytes; mode `120000` |
| `dir` entry (tree block, with its parts flattened) | tree of its entries in git order; mode `40000` |
| `gitlink` entry | a `160000` entry naming the commit ID; no object is fetched |
| version record of a repository | commit: `tree` the root's tree ID, a `parent` for each parent version's commit ID in order, then `meta.git`'s author, committer, headers and message, or the synthesized ones |
| version record of a single-file pin | commit whose tree holds one blob named `pin.<ext>`, mode `100644` |
| a name of the head record | the ref of that name, at the object ID it was pushed with, with its tag objects |
| the default branch | `HEAD` |

**What is listed.** For the owner: `HEAD`, every branch and every tag (a tag object also with its `^{}` line), and every other ref under `refs/`, as git servers do. git's own refspec takes branches and tags on a clone, and the others when they are asked for. For a share link: the one name it follows, or `refs/heads/main` for a link to one version, and `HEAD` at it. A branch whose tip was removed is listed at its nearest first parent that remains.

**Removed versions.** A version whose content was removed (unpinned) ends the history: its children become shallow commits, listed in `$GIT_DIR/shallow`. A clone made before the removal and one made after it have the same IDs for every commit they share.

**Shallow.** `--depth`, `--deepen` and `--unshallow` work with no format change: git passes the depth to the helper (`option depth`), the helper stops the walk there and writes the edge to `$GIT_DIR/shallow`, as it does for removed versions. `--shallow-since` and `--shallow-exclude` are refused.

**Verification before writing.** The head is read and checked as everywhere else: the IPNS record's signature, the head record and the version record's pin signature, the link of every `prev`, and the rollback check against the sequences this machine has seen (`KUNAI_ACCEPT_ROLLBACK=1` accepts a rollback). Every block's hash is checked against the CID that named it. Every tree object is computed from the verified entries and must match the git ID and size the parent entry claims; every commit is computed and must match `meta.git.id`; every file must hash to its entry's blob ID. A single-file version's text is checked against its commit as the CLI checks it. A fetch writes nothing unless every check passes: the objects go into one temporary pack, which is indexed (one `git index-pack`) only after the whole fetch verified.

**Fetching.** The helper walks back from the versions asked for, over all parents, to versions whose commits git already has (or to one with no parent, or to a removed version). It reads the list of versions from the instance to ask for many records at a time; what it accepts is only what it reaches from the signed head. Tree blocks are fetched a level at a time, 16 requests in parallel, for all those versions together; a directory whose tree object git already has is skipped with everything under it, and so is a file git has. Small files are fetched in parallel batches, large files up to 24 chunks at a time and streamed into the pack. Blocks come from the block address (see Direct reads). Where that is the instance itself, or a gateway that serves CAR, the blocks come on streams of up to 64 versions each (see Many versions in one stream), four at a time, each version without what its parents hold; the steps above are the same, reading blocks from the streams as they arrive, and any block a stream did not bring is requested on its own. Existence checks go through one `git cat-file --batch-command` process (git 2.36 or later).

**Pushing.** A push needs the pin's key (the seed). Each pushed commit the pin does not have becomes one version, parents first; the commit's author, committer, extra headers (such as `gpgsig`) and message are stored as raw bytes in `meta.git`, so the version's commit ID is the pushed commit's ID and a clone gets the same commits back. The version's title is the commit's subject line (at most 200 characters; none if empty); `created` is the time of the publish.

- **Names.** Any ref under `refs/`: made, moved, deleted. A move that is not a fast-forward is refused on the default branch, always, and on the others unless git asks for it (`+` or `--force`). A tag that exists moves only when forced. The default branch cannot be deleted: `kunai branches <pin> --default <name>` makes another one the default first. In a new pin the default is `main` if the push has it, else `master`, else the branch `HEAD` names, else the first one. All refs of one push move in one publish; with some refused, the others go on, as with git (`--atomic` refuses all).
- **Refused commits,** each with a message naming the rule: any mode other than `100644`, `100755`, `120000`, `160000` and `40000`, or `100664` and `040000`, which old tools wrote, a name kunai cannot store (not UTF-8, not NFC, two names equal ignoring case, `.git`), an empty directory below the root, a version record over the record cap, and anything over the pin's plan.
- **A long history** goes in pieces: about 1,000 commits or 64 MiB are built, staged and published, then the next. Until the last piece no name moves: each piece's head has the tips so far in `kept`. A push that was cut finds them there and goes on after them. The names move with the last piece. The memory used follows the piece, not the history.
- **What the pin already has** is known from the names' commit IDs, from a list the helper keeps in `$GIT_DIR/kunai/` (which it checks against the signed records before it uses an entry), and otherwise from walking the history.
- **Nothing from a refused push is named.** Every commit of a push that fits in one piece is checked and built before the first request that changes anything. In a longer one a refusal can come after pieces were published; no name has moved then, and `kunai prune` removes them.
- **Building.** The git trees of a commit and its first parent are compared by tree ID; only changed files are read from git and built into blocks, and only the directories above them are rebuilt (`tree::apply`). The built root must have the commit's tree ID.
- **Uploading.** Through the staged upload flow: one `have` for every new block, `stage` in batches of at most 64 blocks and 15 MiB (as CAR streams of up to 64 MiB when there is more than one batch), then the publish: one request for a single commit, and one batch for several (see Batch publish), up to the number the instance takes; a longer push sends several batches.
- **Pacing and retries.** A rate-limited request (429) is signed anew and sent again after its `Retry-After`, or after a growing pause (0.5 s doubling to 30 s) without one, for up to `KUNAI_PUSH_WAIT` seconds in all (default 900); a wait that would go past that fails at once. A push that stops partway can be run again: staged blocks stay a day, published versions are the new base, and the push continues with the commits after them. A batch is published whole or not at all.
- **New pins.** A push to a pin that does not exist yet makes it, with all the history that is pushed. `kunai new` prints the address of the seed's next pin. It takes nothing: the numbers of a seed's pins have no gaps, so a number is used only by what is published under it, and the same address is printed until then. The pin ID must be one the seed makes (any index the CLI would find). The push says that nobody else can open the pin until `kunai share` makes a link; it makes none.
- **When a version at a tip was removed,** the branch is listed at the nearest one that remains. A push onto either is taken; commit IDs are never changed.
- **Single-file pins** (made in the browser or by publishing one file) have one branch and a line of versions, and take no other ref: each pushed commit must hold exactly one file, the pin's `pin.<ext>`, mode `100644`, with text the pin accepts. Its bytes become the version's text; title, media type and language stay as they were.

## Plans and accounts

Limits are instance policy, set per plan in a configuration file. The shipped plans and the file format are in [docs/plans.md](docs/plans.md): `file_size`, `files_per_version`, `bytes_per_version`, `live_bytes_per_pin`, `live_bytes_per_account`, `upload_burst`, `upload_per_hour`, `grants_per_pin` and `fork_size`, each optional. `fork_size` is kept by the client: the instance is not told that an upload is a fork (see [Forks](#forks)).

- **Accounts.** An account is the seed's profile key (`Seed::profile_key`), written like a pin ID. The server learns of it only through claims and the operator's plan assignments.
- **Claims.** `POST /api/v1/claim` with `ClaimBody {schema, claim}`. A `Claim {schema, op, origin, pin, account, ts, sig, account_sig}` is signed by the pin key (`sig`) and the account key (`account_sig`) over `kunai/v2/claim\0` followed by the claim's encoding without both signatures. `op` is `claim` (link) or `unclaim` (unlink); the origin must be this instance's and `ts` within five minutes. Linking is opt-in per pin and may come before the pin's first version. Unpinning a whole pin removes its claim. A claim or unclaim that changes the pin's plan is refused (403 `plan_limit`, naming the plan and the limit) unless everything the pin holds fits the new plan: its largest live file (`file_size`), its largest live version (`files_per_version`, `bytes_per_version`), what it stores (`live_bytes_per_pin`) and, when linking, the receiving account's total with it (`live_bytes_per_account`). An unclaim is checked against the default plan; a claim that moves a pin from one account to another is checked against the receiving account. A claim for a pin with no published version is not counted among the account's pins.
- **Which plan.** A linked pin has its account's plan; an unlinked pin, and an account the operator never assigned, has the default plan.
- **Usage.** `POST /api/v1/usage` with a `CommandBody` whose command (op `usage`, no target) is signed by a pin key or an account key. The answer gives the plan, its limits, the stored bytes and blocks (each block once per pin), the account's total over its linked pins, and which limits are exceeded. Responses are `no-store`.
- **Enforcement.** A publish that would go over a limit is refused with `403 plan_limit`, naming the limit, the plan, the allowed and the reached value. A pin over a live-bytes limit (after a downgrade, say) is read-only for new versions. Nothing is deleted because of a plan, and reads, unpins and unshares never check plans.

## Keys and encryption

Every key a user needs derives from one 32-byte seed. The seed lives in the browser or a key file, and a passkey can back it up.

**Seed and derived keys**

| Key | Derivation (HKDF-SHA256 from the seed) | Used for |
| --- | --- | --- |
| Pin signing key | info `kunai/v2/pin/<index>` | Signing records, grants and commands of pin number `index` |
| Root key | info `kunai/v2/enc/<index>/<epoch>` | The top of a pin's [node keys](#node-keys). Epoch 0 until the pin is re-keyed |
| Owner's key | info `kunai/v2/own/<index>` | Notes only the owner reads: `enc.own` and a grant's `own` |
| Agent's seed | info `kunai/v4/agent/<name>` | The seed of one agent, which derives all of the above for itself (see [Agent seeds](#agent-seeds)) |
| Profile key | info `kunai/v2/profile` | The account key (see Plans and accounts); reserved for author signatures. Not the [account pin](#the-account-pin)'s key |

### Agent seeds

`kunai key agent <name> <file>` derives the seed of one agent from its owner's: HKDF-SHA256 of the seed with info `kunai/v4/agent/<name>`, 32 bytes. A name is 1 to 64 lowercase letters, digits and `-`, and does not begin with `-`.

- **To the agent it is a seed like any other.** It has pins, an account pin and an account key of its own, and could have agents of its own. HKDF is one-way: it does not lead to its owner's seed, nor to that of another agent, and opens none of their pins.
- **The owner derives it again from the name.** `kunai pins --agent <name>` lists the agent's pins, and `--agent <name>` before or after any command uses the agent's seed for it. `KUNAI_AGENT` does the same, for git too. The names are kept in the owner's account pin, sealed, in [`index/agents`](#what-is-in-it), so every device of the owner knows them. A name that is not there is refused, so that a typing error does not open an empty account.
- **The file** is one that is not there yet, with mode 0600. The seed is not printed unless `--print` asks for it.
- **The text says that it is an agent's:** `kunai-seed-v1:…#agent`. The mark is no part of the key, and every reader of a seed takes the text with it or without. A machine that uses such a seed, and an owner who uses `--agent`, links each new pin to the account of that seed before anything of the pin is sent, so that it is kept (see [Plans and accounts](#plans-and-accounts)). `--account=false` does not. If the instance starts no more accounts for that address today (`new_accounts`), the pin is published without one, and the command says so (D391). The instance learns that the agent's pins belong together, as with any account.
- **Nothing the instance is sent or stores ties the agent to its owner:** no name, no common key, no claim. What it can see is what it sees of anybody: from which address requests come, and when. An owner who opens an agent's pins does it from their own address.
- **This cannot be taken back for pins the agent already made.** Whoever has the seed can read, change and remove them. The owner can re-key them, which shuts out who had their links and not who has the seed, and can stop handing the seed out. An owner who has to be sure publishes the content again as a pin of their own.

**Where the seed lives**

- **Browser, first use:** generated on first publish and stored in IndexedDB. The UI labels this state “saved on this device only”.
- **CLI and agents:** a key file at `~/.config/kunai/seed` with mode 0600, or the `KUNAI_SEED` variable.
- **Export:** the seed can be downloaded as a file at any time.
- **Recovery phrase:** the seed as 24 words, by the encoding of BIP 39 with its English list: the 256 bits and the first 8 of their SHA-256, eleven bits a word. It is the seed itself; BIP 39's further step to a wallet's seed is not used. The app offers it at the first pin and `kunai key new` with a new key. It is shown once and three words are asked for.

**Passkey backup**

A passkey does not sign records. It unlocks the seed.

1. The browser asks the passkey for a PRF output with a fixed salt.
2. That output derives a wrapping key.
3. The seed is encrypted with it and stored on the server, keyed by the passkey’s credential ID. The keychain `{schema: 3, seed}` says nothing about how many pins there are: only the account pin does, so the two cannot disagree. A keychain of schema 2, which had a count, is refused by name.
4. On a new device, the same passkey returns the same PRF output, which unwraps the seed.

The server holds only the encrypted keychain. It cannot read the seed or tell which pins belong together.

An account can have up to 50 passkeys, each with a keychain of its own around the same seed. A passkey is tied to the account key when it is made or used: the account key signs `passkey-add` and the passkey signs the request. With that the account can list its passkeys and remove one from any device, also one that is lost. The server learns that those keychains belong to one account key. Removing a passkey deletes its keychain; it does not change the seed.

PRF support is good but uneven, so the device key stays a first-class path. It works in Chrome 116 and later, Safari 18 and later with iCloud Keychain (iOS 18.4 or later for reliability), and desktop Firefox 139 and later. Firefox for Android and some third-party password managers do not support it. Sources: [Corbado PRF guide](https://www.corbado.com/blog/passkeys-prf-webauthn), [caniuse](https://caniuse.com/mdn-api_credentialscontainer_create_publickey_option_extensions_prf).

**Who can read a pin**

| Moment | Kunai server | Cloudflare |
| --- | --- | --- |
| Publishing a pin | No. Only ciphertext and signed records are uploaded | No |
| A pin with no share link | No. Nothing it holds or receives opens the pin | No |
| Making a share link | No. It gets a lookup ID and a wrapped key, not the token | No |
| Opening a share link in a browser, curl or an agent | Yes, what the link covers, in memory for that request | Yes, in transit, because it terminates TLS |
| `kunai get` or `git clone` with a share link | No. Only the lookup ID is sent; blocks are decrypted locally | No |
| The owner reading their own pin, in the app or the CLI | No. Blocks are decrypted on the owner's device | No |

In the browser, the code that handles the seed is served by kunai, so the web client trusts that code. The CLI does not have that dependency.

**Loss**

If the seed is lost and no passkey was added, the pins can never be updated, shared or unpinned by the author. Share links that exist keep working until they end. There is no recovery path.

## The account pin

Every seed has one **account pin**: an ordinary folder pin that holds what belongs to the person and not to one pin. It is where the list of pins lives, so that no device has to guess it.

### Finding it

It is pin number `4294967295 - g` of the seed, with `g` its generation, 0 for a new one. Its signing key, root key and owner's key derive as any pin's. Any device with the seed computes its ID and asks for it: there is nothing to look up and nothing to scan.

- The numbers from 4294967040 up are kept for this. Ordinary pins count up from 0 and never reach them.
- The account pin is the first generation that the instance does not answer with 410 (removed). A client remembers which one it found.
- A client starts a new generation when the history has 4,000 versions, because every version leaves a signed record behind: it publishes the newest contents as generation `g + 1`, then unpins generation `g` whole. If it stops in between, `g` is still the account pin and the next attempt publishes on top of `g + 1`. Share links to the profile end with a generation.

**It is not the account key.** Claims and usage are signed by the profile key, which is what an instance knows an account by. The account pin has a key of its own, and clients never claim it for the account. If the two were one key, a claimed pin's account would be the ID of a pin, and the instance could read off whose account pin it is. Clients claim the account pin **for itself**: its claim names its own pin key as the account. That keeps it where an instance removes pins without an account, or takes none ([docs/plans.md](docs/plans.md)). The instance learns that this pin is somebody's account pin, and not whose.

### What is in it

```
index/                    for the owner only
  favorites
  saved
  agents
  pins/
    000012-1766500000-63  one file for 64 pins
profile/                  may be shared
  profile.json
  avatar.png
```

- **`profile/`** can be shared by an ordinary share link to that path or below it. It has its own node key, so such a link opens nothing else: not `index/`, not the title, not the names beside it. `kunai-core` refuses to make a grant for any other path of an account pin, the whole pin included.
- **Never in it:** the seed, any signing key, a passkey's secret or anything derived from one. It names pins by public key and number.
- **The title** is `Kunai account`, sealed like any title.

All files but the profile's are canonical DAG-CBOR with `schema: 1`; a file with another schema is refused by name.

**`index/pins/<shard>-<updated>-<live>`** holds the pins whose number divided by 64 is `shard` (six digits): `{schema, pins: [row]}` in order of their numbers. The name also says when a pin in it last changed (Unix seconds) and how many of its pins are not removed. The directory alone therefore gives the number of pins and which files hold the newest ones. A row:

| Field | Contents |
| --- | --- |
| `i` | The pin's number in the derivation |
| `pin` | Its public key, 32 bytes |
| `name` | Its title, cut to 200 bytes; empty when it has none |
| `kind` | `text`, `code`, `data`, `html` or `folder` |
| `size` | Bytes of the latest version |
| `n` | How many versions it has |
| `branches`, `tags` | How many of each a repository has; 0 when it is not known. Files with these fields have `schema: 2`, and `schema: 1` is still read |
| `created`, `updated` | Unix seconds |
| `gone` | Only when the pin was removed; every other field but `i` and `pin` is then empty or 0 |

**`index/favorites`**: `{schema, pins: [{row, on, at}]}`, at most 500. `row` is a copy of the pin's row, so that favorites show before any file under `index/pins/` is read; a change to a starred pin rewrites this file too. A pin that lost its star stays with `on: false` until the list is full.

**`index/saved`**: `{schema, links: [{id, link, name, at, ended, on}]}`, at most 500. `id` is the first 16 bytes of the SHA-256 of the link. The `link` is somebody else's secret: it is in this file and nowhere else, and is emptied when the entry is removed.

**`index/agents`**: `{schema, agents: [{name, at}]}`, at most 500, in order of their names: who has a [seed of this one](#agent-seeds), and since when. A name is never taken out, since the agent's pins are found by it.

**`profile/profile.json`**: `{"schema": 1, "name": …, "bio": …, "avatar": "avatar.png", "at": …}`, a name of at most 64 characters and a bio of at most 280. The avatar is a PNG, JPEG, GIF or WebP image of at most 256 kB (262,144 bytes), checked by its bytes.

### Writing to it

A pin is published first. The account pin follows, and its failure never fails or delays the publish.

1. A change is an **operation**: put this row, this pin is gone, star, unstar, save, forget, this link ended, set the profile. It is written to the device's queue before anything is sent.
2. The client fetches the newest account pin, applies every queued operation to it, stages the changed blocks and publishes on top.
3. On a 409 another device was first: back to step 2. The operations say what changed, not what the files should be, so applying them to the other device's version is the merge.
4. Operations leave the queue when the publish succeeds. Otherwise they stay, and the next command or page tries again. One that no longer fits (two devices filled the favorites together) is left out, so that it cannot hold up the others.

The browser keeps the operations themselves, in IndexedDB. The CLI keeps the numbers of the pins that changed, in one file for each key and instance in its config directory, and reads each pin's newest signed record when it writes: a row is then right even if another program changed the pin in between. The CLI does not wait out a 429 for this; it says that the list is behind and exits as it would have.

Applying an operation follows these rules, so that a late one does no harm:

- **Rows:** a pin that is gone stays gone, whatever arrives later. Otherwise the row with more versions wins, then the later `updated`.
- **Stars and saved links:** the later `at` wins.
- An operation that changes nothing publishes nothing.

Adding or changing one pin rewrites the one file of its 64 pins, and the directories above it.

**Size.** A version may hold at most 4 MiB, room for about 25,000 pins. After each write the client unpins all but the newest 4 versions. With at most 4,000 records of history the account pin stays below a fixed 16 MiB. It is not counted as plan usage: it is linked to no account, so the instance does not count it in an account's total, and the app and the CLI leave it out of the figure they show. The instance cannot be asked to treat it differently, because it would have to be told which pin it is. It is bounded like any unlinked pin.

**Rebuilding.** When the account pin does not exist although the seed has made pins, or its index does not open, the client rebuilds the index from the seed: it derives pins 0, 1, 2, … and asks the instance for each until 20 in a row were never used, reads each one's newest signed record, and says that it is doing so. Removed pins are recorded as gone. Favorites, saved links and the profile are kept if they still open; nothing can bring them back if they do not.

### What an instance can still infer

Nothing it stores links the account pin to other pins. Its requests can: a client that publishes a pin and then writes to its account pin does both from one address within seconds, and an operator who logs addresses, or compares the times at which pins change, can guess that they belong together. Clients wait for no fixed delay and add no traffic to hide this. The scan that this replaces told more: it asked for every pin of a seed in a row. The number and sizes of the sealed blocks also give a rough count of the pins, to somebody who knows that this is an account pin.

## Share links

A share link is the only way to give someone else a pin. The owner creates it, for the whole pin or for one file or folder of it. It has one form, which works in a browser, in curl and in an agent's fetch tool:

`https://<host>/s/<token>`

**Token.** 32 random bytes made by the owner's client, base64url without padding (43 characters). Two values come from it, by separate derivations:

| Value | Derivation (HKDF-SHA256 from the token) | Who sees it |
| --- | --- | --- |
| Lookup ID | info `kunai/v2/grant/lookup`, 32 bytes | The server: it names the grant |
| Wrapping key | info `kunai/v2/grant/wrap`, 32 bytes | Nobody but a holder of the token, and the server during a request that presents it |

Neither gives the other or the token.

### Grants

A **grant** is a DAG-CBOR record the pin key signs (domain `kunai/v2/grant\0`). The server stores it. It is not a block on IPFS.

| Field | Meaning |
| --- | --- |
| `schema` | `4`; `3` before, and `2` in a grant from before names, which follows the default branch or shows one version |
| `origin` | The instance's origin; an instance refuses a grant made for another |
| `pin` | Pin public key |
| `lookup` | The lookup ID |
| `version` | A version record's CID, or null to follow a name |
| `follows` | The handle of the branch or tag the link follows, when that is not the default branch; left out otherwise. It is in the signed head, so it tells the instance nothing that it does not see when the link is read |
| `body` | `{key, epoch, name, route, follow, ref, fork, forked}` sealed under the wrapping key, with associated data `kunai/v2/grant/body` ‖ pin ‖ lookup ID: the node key of the path, that node's own epoch, its last name (null for the whole pin) and its route (empty for the whole pin). `follow` is the handle of the branch or tag the link follows and `ref` its name; both left out for the default branch, or when `version` is set. `follow` has to be the same as `follows`. `fork` is true when the reader may make a [fork](#forks). `forked` is what the pin is itself a fork of, in a link to a path: its holder cannot open the metadata that says it to others |
| `own` | `{path, label, follows, fork}` sealed under the owner's key, with associated data `kunai/v2/grant/own` ‖ pin ‖ lookup ID |
| `expires` | Unix seconds, or null |
| `window` | Seconds after first use at which the grant ends, or null. At most 30 days |
| `created` | Unix seconds, set by the signer |
| `ext`, `crit`, `sigs` | As in the other records (see [Schema 4](#schema-4-the-v1-candidate)); `sig` before |

- `body` and `own` are padded to a multiple of 512 bytes before sealing (a 4-byte big-endian length, the value, zeros), so their size does not give away a path or a label.
- The path is sealed and not a field in the clear, because file names never appear outside sealed data. A person whose link covers `src/api` learns the name `api` and not `src`.
- **What a link follows.** A name's version is looked up in the signed head at every read. When the name is gone, the link answers as one that ended. A link shows the version it follows and, by number, versions in that version's history; no others. Whoever holds the whole pin's key could open the other branches' blocks too: what a link shows limits the instance and honest clients, not the key.
- The server cannot check that a grant's key is right. A grant with a wrong one is a link that does not work.
- The grant's ID, for revoking it, is the dag-cbor CID of the signed record. People see the first 10 characters of the lookup ID in base64url.

**Creating.** `POST /api/v1/grants` with `GrantBody {schema, grant}`. The server checks the signature, the origin, that `created` is within five minutes of its clock, that the pin exists and is not denied, that a named version is one of its live versions, that the grant has not already ended, and the plan's `grants_per_pin`. It answers when the grant is durably stored. Sending the same grant again is a no-op, so a client that did not hear the answer can ask again. A different grant with a lookup ID in use is refused.

**Listing.** `POST /api/v1/grants/list` with a signed command (op `grants`). The answer has, for each live grant, the newest first, the signed record and the server's `first_used`, `last_used` and `ends`. The owner's client opens `own`. `last_used` is kept to the minute.

**Revoking.** `POST /api/v1/grants/revoke` with a signed command (op `unshare`, `target` = the grant's CID). The row is deleted, and deleted bytes are overwritten in the index (`secure_delete`), before the answer. Revoking a grant that is not there succeeds. So that a copy of the creating request cannot bring the grant back, its lookup ID is remembered as revoked until the signed `created` is too old to be accepted. The same is kept for a grant that ended or went with its pin.

**Ending.** A grant ends at the earlier of `expires` and `first_used + window`. The first request that uses it, through the server or by its lookup ID, writes `first_used` durably before it is answered. An ended grant is deleted by the request that finds it so, and by a sweep every minute (`KUNAI_GRANT_SWEEP_SECS`). There is deliberately no strict one-time link: link previews and mail scanners would use it up.

**What else deletes grants.** Unpinning a whole pin, or denying it, deletes all its grants. Unpinning or denying a version deletes the grants that name that version. All in the same transaction as the change.

**Answers.** A link that never existed, has ended, was revoked, names a removed version, wraps a key that no longer opens its path, or covers a path the latest version does not have, gets one and the same 404: the “turned off” page for a browser, `link: this link does not work: it may have expired or been turned off` as text otherwise. A link that works and is asked for a version number it does not show (never made, removed, or on another branch) answers 404 `version_not_found`: its holder can tell the numbers it shows from its answers anyway. An address with fewer than the 43 characters of a token never was a link; a browser is told that part of it is missing, and nothing is looked up.

### Reading through the server

A request to a link's address presents the token. The server derives the lookup ID and the wrapping key, finds the grant, checks that it has not ended, unwraps the node key, walks the route from the signed version, decrypts what was asked for and answers. The token, the wrapping key and the node keys live in memory for that request only.

`<link>` is `/s/<token>`, or `/s/<token>/v/<n>` for one version by number (a grant that names a version answers only for that one). Without a number, a link that follows the pin shows the newest version that remains.

| Request | Answer |
| --- | --- |
| `<link>`, `Accept: text/html` | The app's page |
| `<link>`, otherwise, or `<link>/raw` | The exact text of a single file; a plain-text index of a folder |
| `<link>/files/<path>` | A page, or bytes when the client does not ask for HTML |
| `<link>/raw/<path>` | The bytes |
| `<link>/ls`, `<link>/ls/<path>` | JSON: one directory's entries, or one entry |
| `<link>/bundle` | A tar of everything the link covers |
| `<link>/about` | What the link is and how to use it, as JSON (see [What a link says of itself](#what-a-link-says-of-itself)) |
| `/s/<token>/after/<n>` | The first version after number `n`, waited for (see [Following a link](#following-a-link)) |

Paths are relative to what the link covers. A link for one file has no paths below it. Each name is percent-encoded: every byte but `A-Z a-z 0-9 - . _ ~`.

Every response is `Cache-Control: no-store` with `Referrer-Policy: no-referrer` and `X-Robots-Tag: noindex`, and has `Link: </agents.txt>; rel="help"`. Neither the address nor the token is written to a log, an error or a metric: the access log and the counters have the route's pattern only.

### Following a link

**Tags.** Every answer to a link has an `ETag` made from the version's CID and the form of the answer: `"<version CID>.<form>"`, where the form is `text`, `raw`, `ls`, `tar` or `about`. When the link follows a named branch or tag, a dot and the name's handle in base64url come after it. The page for a browser has a weak tag, which also changes with the build of the app and when there is a newer version. A tag tells nothing new: `Kunai-Version` names the version, and the handle is in the signed head that anyone can read.

`If-None-Match` with that tag answers `304` with no body while the link shows that version. No key is unwrapped and no block is read. `*` and the bare `"<version CID>"` match too. What the link follows is in the clear part of its grant. In a grant from before schema 4 it is sealed with the key; there the tag says it. Because nothing is opened, a 304 does not say that the path in the address exists.

`HEAD` answers the headers of a GET. It decrypts no content and reads no block. What only the content would tell is left out: `Content-Length`, `Content-Type` and `Content-Disposition` of a file, and whether a path exists. For a grant from before schema 4 it unwraps the key once, to learn what the link follows.

**Waiting, with headers.** A GET with `If-None-Match` and `Prefer: wait=<seconds>` (RFC 7240) is held until the link shows another version, and then answers 200 with it, or until the time runs out, and then answers 304. `Preference-Applied: wait` says that it was honoured.

**Waiting, with an address alone.** `GET /s/<token>/after/<n>` answers 200 with the first version after number `n` in the history of what the link follows, at once if there is one; or `204` with the current `Kunai-Number` when the time runs out. Whoever goes on from the number of each answer sees every version in order. A removed version is passed over. A grant from before schema 4 is opened first, to learn what the link follows; the key is let go before the request is held. A branch that is moved back to an older version has nothing after `n`; its tag does change.

**Waiting, without the server seeing the token.** `GET /api/v1/grants/<lookup ID>/after/<seq>` is held until the pin's signed record has a `seq` higher than the one given, and answers `{"seq": …}`, or 204 when the time runs out. It says no more than that something changed in the pin; the client reads and checks the rest.

- **The longest hold** is `KUNAI_WAIT_MAX` seconds (default 50). A longer request is shortened, not refused. 0 turns waiting off: every hold ends at once.
- **What a hold keeps** is the pin's ID, the lookup ID, the handle and the request itself. It has unwrapped no key. The request itself includes the token, which is needed to open the next version: it is in the server's memory for as long as the request lasts, as for any request.
- **What ends it.** A new version, the time, a revoke, the end of the grant, the removal of the pin, and the server's stop. A link that ends during a wait gets the 404 of a fresh request at that moment. A server that stops answers 304 or 204, so the client asks again.
- **Waking.** A publish wakes the waiters of its pin and no others. At most 16 of them are answered at one time.
- **Caps.** `KUNAI_WAITS_PER_LINK` (64), `KUNAI_WAITS_PER_IP` (64) and `KUNAI_WAITS` in all (half of `KUNAI_MAX_CONNECTIONS`). Over one of them: 429 `too_many_waits` with `Retry-After`.
- **A link that cannot change** (made for one version, or with `/v/<n>`) is never held. A conditional GET answers 304 at once with `Kunai-Changes: never`, and `/after/<n>` answers 409 `never_changes`.

### What a link says of itself

`GET <link>/about` answers JSON. It opens the link as a read does.

| Field | Meaning |
| --- | --- |
| `kind` | `text`, `file` (not text), `folder`, or `repository` (pushed with git) |
| `pin`, `version`, `number`, `latest` | As in the headers |
| `follows` | `default branch`, `branch`, `tag` or `version`. Never the name |
| `ends` | Unix seconds at which the link ends as things stand, or null |
| `paths` | Addresses that read it: `raw`, `v`, and as they apply `file`, `ls`, `bundle`, `after`, `proof`. `{path}` and `{number}` are to be filled in |
| `wait` | `{seconds, next, how}`: the longest hold, the address that waits for the next version, and how; null when the link cannot change |
| `fork` | Whether the link allows its reader a [fork](#forks) |
| `forked_from` | What the pin says it is a fork of, `{pin, version}`, or null |
| `timestamp` | `{state, block, time}`: `none`, `pending` or `complete`, with the block's height and time, or nulls (see [Timestamps](#timestamps)). The instance's word |
| `help` | The address of `/agents.txt` |

`GET /agents.txt` is plain text of under 80 lines that tells an agent how to read a link, check and wait for a change, and install the CLI, with the instance's own address in it. `GET /agents/skill.md` is the skill file for coding agents ([docs/agents/SKILL.md](docs/agents/SKILL.md)). Both are the same for everybody, name no pin, and may be cached for a day.

### Forks

A fork is a new pin under the reader's own key, made from what a share link shows. It says in sealed data what it is a fork of.

- **Allowing one.** `kunai share --allow-fork`, a switch in the app's Share panel, or `allow_fork` in the `share` tool set `fork` in the grant's sealed body. It is off by default, and `/about` answers it. **This is a permission and a record of it, not a barrier.** Whoever can read can copy; nothing here prevents that, and nothing can. What it does: kunai's own tools ask for it, and a fork they make says where it is from.
- **Making one.** `kunai fork <link>`, the `fork` tool, or the Fork button of the link's page. A text or a folder: the version that the link shows, sealed again under keys of the new pin. A repository: its history, as far as the link opens it, with the same commit IDs. `--no-history` takes the version alone. A link that does not allow it is refused with the advice to ask whoever sent it. A repository whose history the link does not open to its beginning (it was re-keyed) is refused and pointed to `--no-history`.
- **In the app** a text or a folder of up to 64 MiB is forked in the browser. For more than that, and for a repository, the page shows the command.
- **The origin** is `{pin, version}`, a public key and a version record's CID, never a link. It is in the metadata of every version of the fork and in the sealed names of its head, and clients write it on in each. A link to a path of the fork has it in its sealed body. So every reader of the fork finds it, from any version. kunai's tools always show it, and have no flag to leave it out.
- **What a reader can check of it** without a link to the origin: that the version's record exists, and that the origin's pin signed it; and by when it existed, if its proof can be fetched. Not what it holds, nor that the fork came from it: that is the word of whoever made the fork. The app asks only when the reader presses for it.
- **What the instance can see.** No request, row, log line or clear field of one pin holds an ID of the other. It is not told that a pin is a fork, so a plan's `fork_size`, the most bytes of distinct contents that a fork may hold, is checked by the client before it uploads anything. What stays: both come from one address within minutes, and the sealed sizes of equal files are equal. And a server that is asked to show a fork through a share link opens its metadata for that one answer, as it does its title.
- **A fork is a full copy** and counts against the plan of whoever made it.
- **In git a fork is another remote.** Fetch from the origin's link, merge, push to the fork.

### Reading without the server seeing the token

`kunai get`, `kunai verify`, `git clone` and the page's own verification derive the lookup ID locally and ask `GET /api/v1/grants/<lookup ID>`. The answer is the signed grant record (`application/cbor`, `no-store`) or the same 404. The client checks the pin's signature on it, unwraps the node key, and then fetches ciphertext and signed records by pin ID and CID as an owner does. The token never leaves the machine.

This request counts as a use: it starts the window and sets `last_used`.

### What revoking does and does not do

After a revoke or an end, the link answers as if it never existed, on the instance and for clients that ask it for the wrapped key. The server can no longer read what only that link covered. It does not reach into other machines: someone who used the link may have kept the text, and someone who unwrapped the key and kept it can still open this path in the pin's ciphertext, in later versions too, until the path is [re-keyed](#re-keying-a-path) (`kunai rekey`, or "Lock out past readers" beside Revoke). A grant that names one version limits what the server and honest clients serve, not what its key could open. The app says this where links are revoked.

### Pins without a link

| Address | Answer |
| --- | --- |
| `/p/<pin id>`, `/p/<pin id>/v/<n>`, `/v/<version CID>` and anything below, plain | 403 and `this pin is private. Its owner can create a share link for it.` The same whether or not such a pin exists |
| The same, `Accept: text/html` | 403 and one fixed page that names nothing. In the owner's browser it opens the pin with the owner's key, on the device |

The owner's page keeps a path inside a repository behind the `#` (`/p/<pin id>#/src/main.rs`), so opening a folder of one's own pin sends no name to the server. A branch or tag goes there too: `/p/<pin id>#@dev/src/main.rs`, with the name percent-encoded as one segment (`#@feature%2Fx/…`), and `#@tags%2Fv1.0/…` for a tag. A browser never sends what follows the `#`, so this address can be bookmarked or sent to one's own other device; there the page derives the key from the seed, opens the names and finds the branch. Without the seed it shows nothing.

Pin IDs and CIDs are not secret and not enough to read anything: blocks, records and IPNS records are ciphertext and signatures that the IPFS network serves too. The API routes for clients (`/api/v1/pins`, `blocks`, `ipns`, `car`) therefore answer to anyone who has the ID.

### Limits on links

- **Per pin:** the plan's `grants_per_pin`, counting live grants.
- **Reads:** a token bucket per address over link requests and grant lookups.
- **Waits:** see [Following a link](#following-a-link). A held request takes one token when it begins.
- **Failed lookups:** a small token bucket per address. A lookup that finds nothing takes from it; while it is empty, every link request of that address gets 429 without a lookup. Tokens have 256 bits, so this protects the server's work, not the tokens.

## Timestamps

A proof shows that a pin's key had signed one exact version by a given Bitcoin block. Of two claimants it shows who can prove the earlier date. **It does not show who wrote something.** kunai says "Existed by <date>" for what a proof shows, and "Author says <date>" for the version record's own `created`, which its signer could choose.

**What is stamped** is the version record's CID: the SHA-256 digest in it, which is the hash of the signed record's bytes. A calendar does not get it. It gets `SHA-256(digest ‖ nonce)`, with 16 random bytes for each stamp, the same to every calendar of that stamp: no digest, name, title, pin ID, link or token. The nonce is the first step in the proof, so whoever has the proof can follow it, and nobody else can tell what was stamped. Proofs of session 14 have no such step and stay valid.

**The format** is a detached [OpenTimestamps](https://opentimestamps.org) proof (`.ots`, version 1) of that digest, as other tools read it: the raw version record is the "file" that it is for. kunai takes append, prepend and SHA-256 steps, and pending and Bitcoin ends. Any other step is refused, and other kinds of ends are left out.

| Limit | |
| --- | --- |
| A proof | 32 KiB |
| Steps in all, and one after another | 2,048, 256 |
| Ends | 32 |
| A value on the way | 4 KiB |
| An answer of a calendar or source | 10,000 bytes |

**Calendars** come from one list, for sending, for completing and for what is accepted in a proof: `KUNAI_CALENDARS`, by default the four public ones (`alice.btc.calendar.opentimestamps.org`, `bob.btc.calendar.opentimestamps.org`, `finney.calendar.eternitywall.com`, `btc.calendar.catallaxy.com`). A list has at least two; `off` sends nothing and still checks proofs of the public ones. A proof that names any other calendar is refused with `proof_calendar`, and the address that is asked is the list's entry, never the proof's. No redirect is followed.

**Block headers** come from at least two sources, which must agree: `KUNAI_BITCOIN_SOURCES`, by default `https://blockstream.info/api` and `https://mempool.space/api`, and a node of one's own, `KUNAI_BITCOIN_NODE` (`http://user:password@host:8332`), if set. Each must give a header whose double SHA-256 is the hash that it named. The kunai instance is not a source of a header, also when the list names it. A source learns the height that was asked for.

**Making one**

1. `kunai stamp <pin>` sends that value to every calendar on the list, from the machine, and joins the answers into one proof. One answer is enough. The proof is kept under `proofs/` in the configuration directory, and uploaded. A version that has a proof is not sent again.
2. `kunai share` and `publish --share` do the same for the version they share, if it has no proof. The link is made and printed before that, and all of it takes 5 seconds at the most. What fails is a warning.
3. `POST /api/v1/proofs/stamp` has the instance do it, which is how the app does. The instance does the same with the calendars of its own list.
4. Nothing else stamps. Publishing does not.

**Completing one.** Bitcoin confirms within hours. The instance asks the calendars again about each pending proof it holds: after `KUNAI_STAMP_PAUSE_SECS` (30 minutes), then after twice as long each time, up to a day, and gives up after 60 tries, until its owner asks again. `kunai stamp <pin> --upgrade` does it from the machine, and `kunai stamp --upgrade` does it for every pending proof kept there. A pending proof proves nothing yet.

**What the instance checks.** An uploaded proof is untrusted. It has to be for a version of the pin that signed the request, within the limits, and name listed calendars only. One that names a Bitcoin block is `complete` only after the instance has compared it with a header that its own sources agree on; until then it is `pending`. A complete proof is not replaced by a pending one. This spares readers a look at bad proofs. It is not what they rely on.

#### Where a proof is

- **With the pin.** Each time the owner's client signs a head, it seals the complete proofs that the instance holds and the head does not name yet. Each goes into a raw block of its own, under the root key that its version is under, and the client gives those blocks to the instance (`POST /api/v1/aside`). `names.sealed.proofs` is then a list of `[version CID, block CID]`, in order of the versions, at most 4,000. The proof travels with the pin from then on: whoever has the head and the key finds it by its CID, wherever the pin's blocks are. Backups hold these blocks. `reindex` cannot see from the signed records that they are the pin's, so it takes that from the old index; with no old index they are lost, as grants are, and the client can stamp and give them again.
- **With the instance.** A proof that was completed since the last head is in the instance's index until the next one.
- **Who can read it.** Whoever has the root key reads the list and the blocks. The instance serves the proof of the version that a link shows, whatever the link covers, so the holder of a link to one file gets it too. A client asks the instance, looks among its own files, and then in the pin's head. The first proof that is complete and checks out counts.
- **What the instance learns** from the blocks: that these belong to the pin and to no version's tree. It knows that a version was stamped anyway, since it completed the proof.

**Reading one.** `GET /s/<token>/proof` answers the proof of the version that the link shows, or 404 `no_proof`; `/s/<token>/v/<n>/proof` that of another version. The type is `application/vnd.opentimestamps.v1`. Every answer to a link has the header `Kunai-Timestamp`: `none`, `pending`, or `complete; block=<height>; time=<Unix seconds>`. It is not about the signature, which every version has. A client that keeps the link to itself asks `GET /api/v1/grants/<lookup ID>/proof/<version CID>`. The owner asks with a signed command: `POST /api/v1/proofs/get` for one, `POST /api/v1/proofs/list` for what the instance holds of a pin. **Nobody else is told whether a version has a proof,** since that would say that it was shared, and when: `GET /api/v1/proofs/<anything>` is one 404 for all, and nothing is looked up for it (D373). The block address never serves a proof. A proof goes with its version when that is removed.

**Checking one.** `kunai proof <pin or link>` takes the version as `kunai get` does, checks the signature, and follows the proof from the version's CID to the block's Merkle root. It takes the instance's word for nothing. When "Existed by" is more than three hours before "Author says", it warns that both cannot be true: a block's own time may be off by about two hours. Each refusal has a code:

| Code | |
| --- | --- |
| `proof_invalid` | Cut short, too large or too deep, or with a step that kunai does not take |
| `proof_other_version` | For another version |
| `proof_calendar` | Names a calendar that is not on the list |
| `proof_mismatch` | The block has another Merkle root |
| `headers_disagree` | Two sources give different headers |
| `headers_missing` | Fewer than two sources answer |
| `no_proof` | There is none |

**Limits** are the instance's: `KUNAI_RATE_PIN_STAMPS_PER_HOUR` (12) and `KUNAI_RATE_IP_STAMPS_PER_HOUR` (60), for stamping and uploading together.

### Made after a block

A version's `after` is `{height, hash}`: a Bitcoin block whose hash its maker had. Nobody could know that hash before the block was found, so the version was not made before it. With a proof, that puts a version between two dates.

It is off by default: `kunai publish --after`, `kunai update --after`. The client asks two of its header sources for the newest height, takes the lower of the two less 2, so that a block that Bitcoin drops is not named, and asks both for that block's hash. If they differ, nothing is published. This tells those sources the machine's address, and that somebody there wants a recent block: nothing else about the pin. The field is in the clear, so anyone who can fetch the record can read it.

`kunai proof` checks it with two sources and prints "Not before <date>", the block's own time. It says nothing about when after that block the version was made.

### Sources

A version may name what it was made with: `kunai publish --source <pin or link>`, more than once if need be, and `kunai update` too. Each entry of the sealed `sources` is `{pin, version, content}`: a public key, a version record's CID, and the git ID of what was used of it (a file or a folder), if the client could open it. A link given to `--source` is opened to look these up, and is then dropped: it is in no record, sealed or not. `--source -` takes the links from `KUNAI_LINK`, which keeps them out of the shell's history. The next version names its own sources, or none.

`kunai verify` and `kunai proof` show each source with what can be checked without a link to it: whether the version's record exists on this instance, whether that pin signed it, and by when it existed if its proof can be fetched. They never say more than that. What the source held, and that it was really used, is the word of whoever made the version. Asking for a source's record tells the instance that somebody at this address is interested in both.

## HTTP API

Writes are authenticated by the signed records themselves, so the API has no sessions or tokens. An account is a key too (see Plans and accounts).

| Method and path | Purpose |
| --- | --- |
| `POST /api/v1/publish` | Create a pin or add a version |
| `POST /api/v1/publish/batch` | Any number of versions and the moves of names, in one commit |
| `POST /api/v1/prune` | Remove versions that no name reaches |
| `POST /api/v1/grants` | Create a share link's grant |
| `POST /api/v1/grants/list` | A pin's grants, for its owner |
| `POST /api/v1/grants/revoke` | Delete a grant |
| `GET /api/v1/grants/<lookup ID>` | The signed grant with its wrapped key, for clients that open a link locally |
| `GET /api/v1/grants/<lookup ID>/after/<seq>` | Hold until the pin's record is newer than `seq` (see [Following a link](#following-a-link)) |
| `POST /api/v1/unpin` | Remove one version or a whole pin |
| `POST /api/v1/have` | Which of these blocks a pin holds or has staged |
| `POST /api/v1/stage` | Stage a batch of blocks for a pin's next repository version |
| `POST /api/v1/stage/car` | Stage many blocks from one CAR stream |
| `POST /api/v1/claim` | Link a pin to an account, or unlink it |
| `POST /api/v1/aside` | Give the instance blocks of a pin that no version leads to: a `StageBody` with the signed command `aside`. They hold proofs, which the instance is not told. They count as the pin's bytes, at most 16,000 of them |
| `POST /api/v1/proofs/stamp` | Have a version stamped: the signed command `stamp`, whose target is the version. 201, or 200 when it has a proof (see [Timestamps](#timestamps)) |
| `POST /api/v1/proofs` | Upload a proof: `ProofBody {schema, command, version, proof}`. The command is `proof`, and its target the hash of the version and the proof's own CID |
| `POST /api/v1/proofs/get` | The proof file of one version: the signed command `proof-get`, whose target is the version |
| `POST /api/v1/proofs/list` | JSON: what the instance holds of a pin's proofs, `{pin, proofs: {<version CID>: {state, block, time}}}`. The signed command `proofs` |
| `GET /api/v1/grants/<lookup ID>/proof/<version CID>` | The proof file of a version that the link shows |
| `GET /api/v1/proofs/<anything>` | 404 `no_proof`, always the same |
| `POST /api/v1/reports` | Report a share link: JSON `{link, reason}`. `/report` is the same as a form |
| `POST /api/v1/usage` | A pin's or account's plan, limits and usage |
| `GET /s/<token>` and below | Read through a share link (see [Share links](#share-links)) |
| `GET /agents.txt`, `/agents/skill.md` | How an agent reads and follows a link here |
| `GET /p/<pin id>`, `/v/<version CID>` and below | That the pin is private; the owner's page in a browser |
| `GET /api/v1/car/<version CID>` | One version's record, trees and blocks as a CAR stream of ciphertext (see One-stream fetch) |
| `POST /api/v1/blocks` | Up to 256 blocks in one answer (see Several blocks in one request) |
| `POST /api/v1/car` | The same for up to 256 versions of a history, each block once (see Many versions in one stream) |
| `GET /api/v1/pins/<pin id>` | JSON: head and version list |
| `GET /ipfs/<cid>` | Raw block bytes, ciphertext or signed records (see [The block address](#the-block-address)) |
| `GET /ipns/<pin id>` | The signed IPNS record |
| `GET /api/v1/ipns/<pin id>` | The same, never from a cache |
| `GET` and `PUT /api/v1/keychain` | Fetch or store the passkey-encrypted keychain |
| `POST /api/v1/passkeys`, `/passkeys/add`, `/passkeys/remove` | One signed command of the account key: list its passkeys, tie one to it (with the passkey's own signature in the headers of `GET /keychain`), or delete one's keychain |
| `GET /healthz` | `{"up": …, "accepting_pins": …}` and nothing more. 200 while kunai can serve and accept writes, 503 when the block store does not answer or the index takes no writes. The operator's address (`KUNAI_OPERATOR_BIND`) answers the same path in detail: see docs/self-hosting.md |

**Publish**

The body carries the signed version record, the signed head record, the signed IPNS record and, for a single-file version, the content block. A repository version carries no content: its blocks were staged (see Uploading a repository). The server then:

1. Recomputes every CID and rejects any mismatch.
2. Verifies every signature against the pin key.
3. Checks the numbers, the parents and that the head replaces the current one (see [Moving names](#moving-names)). For a schema 2 head: that `n` is the current head plus one and that `prev` is the current head.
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
| `ETag` | The version and the form of the answer (see [Following a link](#following-a-link)) |
| `Kunai-Changes` | `never`, on an answer that shows one fixed version |

**Caching and privacy rules**

- A block (`/ipfs/<cid>`) never changes and is ciphertext: it is served as immutable, and purged from the edge when removed.
- An answer that holds decrypted content is `no-store`, everywhere. So is every answer to a link request or a grant request, whatever its status.
- The access log has, for each request, the method, the route's pattern, the status and the time. Never the path, on any route: a link pasted into the wrong address would be in it. A request that matches no route is logged as `(no route)`. Query strings are never logged. Libraries log at `info` at most, whatever `RUST_LOG` says, because below that they write out what they parse. Every response sends `Referrer-Policy: no-referrer`.
- A reverse proxy in front has its own log. [docs/self-hosting.md](docs/self-hosting.md) says how to keep `/s/` paths out of it. The shipped Compose file has no proxy.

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

This is what [Reading through the server](#reading-through-the-server) serves. A path is resolved from the version's root tree on every request; each directory on it is checked as in Verifying a path. A path that does not exist is 404.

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

## Storage and IPFS

One store holds the content. It is object storage: R2, any S3-compatible store, or a directory of a small instance. Every block is served from it over HTTPS by its hash. Kubo holds no content: it announces where the content is, and publishes IPNS records.

### The block store

| Object | What it is | Reachable from outside |
| --- | --- | --- |
| `ipfs/<cid>` | One block: ciphertext, or a signed record. `<cid>` is the canonical CIDv1 in base32 | Yes |
| `ipfs/bafkqaaa` | The empty identity block, which IPFS clients ask for to see if an address is a gateway | Yes |
| `ipns/<pin id>` | The pin's latest signed IPNS record | Yes |
| `removed/<pin id>/<n>`, `removed/<pin id>/all` | A marker that version n, or the whole pin, was removed, for `reindex` and `restore`; empty if the owner did it, `instance` if the instance did | **No** |
| `packs/<name>` | Many small blocks in one object (see [Packs](#packs)). `<name>` is random | **No** |
| `meta/layout` | The version of this layout (3) | **No** |

The names are the paths of IPFS's [trustless gateway specification](https://specs.ipfs.tech/http-gateways/trustless-gateway/), so a CDN or the store's own public address answers the same requests as the server, with no server in the path. Each object carries its `Content-Type` (`application/vnd.ipld.raw`, `application/vnd.ipfs.ipns-record`), its `Cache-Control` and, for a block, `Content-Disposition: attachment; filename="<cid>.bin"`.

The index, grants, keychains and denylist are never in the store. A store with objects under `blocks/` was made by a kunai before this layout and is refused by name.

### Packs

In object storage each request costs a round trip, and a repository is thousands of blocks of a few hundred bytes. Small ones that arrive together are written as one object. Packs are how the server stores blocks; no hash, record, answer or client format knows of them.

- **What goes in.** The blocks of one group of an upload (`stage`, a stage stream, `restore`) that are at most 64 KiB, if they are at least 4. Larger blocks and signed records (heads, versions, and the block of a single text) stay one object each. `KUNAI_PACKS` is `on`, `off` or `auto`: `auto` packs with `s3`, unless `KUNAI_BLOCK_URL` names another address than the server's, since such an address has no packed block until its CDN is told (below). A local directory gains nothing and is not packed. What is packed is read whatever the switch says.
- **The object** is a CARv1 stream without roots, of at most 4 MiB of blocks: it says by itself what it holds, and every block in it can be checked against its hash.
- **The index** has `packed(cid, pack, start, size)` and `packs(name, size, created, finished, wasted)`. A block is in the store if it has a row in `packed` or an object of its own.
- **Writing.** (1) A row in `packs`, unfinished. (2) The object. (3) In one transaction: the pack is finished and each block has its row. (4) The upload's own rows, then the answer. After a kill between any two, nothing was promised; an unfinished pack is deleted after an hour.
- **Reading.** `/ipfs/<cid>` answers as for any block, by a range read of the pack. A stream of a version reads packs whole and keeps the last 32 MiB of them. A look at `packed` comes before each read, also of a pack in memory.
- **Removing.** The row goes first, and from then on nobody is given the block: at once, as before. A pack with no rows left is deleted at the same time. Otherwise the bytes are in an object that has no public address, and the pack is written again without them: one minute after the first removal, so that a wave of them costs one rewrite, and **within an hour** on a server that is up and whose store answers. A takedown (`deny`, `remove`) does not wait. `kunai_packs_oldest_seconds` is the longest wait, with an alert over an hour.
- **Rewriting.** The new pack is stored, then the rows move that still point at the old one, then the old one is deleted. A reader that finds the old one gone looks at the row again. A block removed during the rewrite keeps its place in the queue.
- **Without the index** packs are found by listing `packs/` and reading them. `reindex` and `restore` do that first, so that all blocks are there; what no pin names is then released as usual. `fsck` reports packs the index does not know and packs that are gone, and `--repair` takes in the first and forgets the second.
- **Backups** hold blocks one by one under their hash, as before, whatever the store does. A backup can be restored into a store of either kind.
- **Layout 3** differs from 2 only in allowing `packs/`. The migration writes the number; no object moves. A kunai-server that knows only 2 refuses the store, since it would not find packed blocks.
- **At a public address** of the store a packed block is 404. The CDN then asks kunai-server for the same path, and may cache the answer: with that rule every block has its address there, for strangers too. kunai's own clients ask the server themselves.

What this tells whom: the store's operator sees which small blocks arrived together, which the times of the objects told it before. A stranger sees nothing new.

### The block address

`KUNAI_BLOCK_URL` is the address blocks are read from. Unset, it is the server itself (`KUNAI_PUBLIC_URL`). Set, it is a public address of the store, with a CDN in front.

| Request | Answer |
| --- | --- |
| `GET`, `HEAD /ipfs/<cid>?format=raw`, or `Accept: application/vnd.ipld.raw` | The block. `Content-Type: application/vnd.ipld.raw`, `Content-Disposition`, `Etag: "<cid>.raw"`, `Cache-Control: public, max-age=31536000, immutable`, `X-Content-Type-Options: nosniff`, `X-Ipfs-Roots`, byte ranges |
| `GET`, `HEAD /ipfs/<cid>?format=car` with `dag-scope=block` or `entity` | A CAR of that one block (server only). `dag-scope=all` is refused: a version record links to the whole history. `GET /api/v1/car/<version CID>` streams one version |
| `GET`, `HEAD /ipns/<pin id>?format=ipns-record` | The signed IPNS record, cacheable for the TTL it gives itself (5 minutes) |

The server adds what a plain store cannot: 410 for a removed block and 451 for a denied one, instead of 404. Without `format` and `Accept` it answers with the raw block, as a store does. Paths below a CID and other formats are 400.

**What may be cached.** Everything under `/ipfs/`, for ever, whatever the query string says. A removed block is deleted from the store first and then purged from the CDN: from Cloudflare (`KUNAI_CF_ZONE`, `KUNAI_CF_TOKEN`) or by a hook (`KUNAI_PURGE_HOOK`, an address that gets `POST {"urls": [...]}`).

**What must not be reachable.** Only `/ipfs/` and `/ipns/`. An S3 bucket policy can say so; a public address of an R2 bucket serves every object by name, so it needs the CDN rule in [docs/self-hosting.md](docs/self-hosting.md). `kunai-server check-block-url` tests the address from outside.

**Clients learn it** from the header `Kunai-Blocks` on every answer of the API; a page of the app has it as `data-blocks`. The CLI uses it only if it is `https`, or if the instance itself is plain `http`. It need not be trusted: every block is checked against its hash by whoever fetches it.

### Direct reads

- `kunai get`, `kunai verify`, `git clone` and `fetch`, and the app ask the server for the signed IPNS record, the version list and a link's grant. Everything else is a block, fetched from the block address, a bounded number at a time (16; 6 in a browser), checked and decrypted on the device.
- Where the block address is the server itself, the CLI may take a whole version as [one stream](#one-stream-fetch) instead. Where it is not, it never does.
- A block that does not match its hash is an error. It is not asked for elsewhere.
- The app reads files of up to 100 MiB. For its owner a larger one is a name, a size and the `kunai get` command, as at a link.
- A block that the address does not have (404, or the 403 of a store that lists nothing) is asked for once at the server with `HEAD`. If the server has it and it is at most 64 KiB, it may be in a [pack](#packs) and is fetched there; of the others the answer says why not: removed, denied, or lost.
- **A range** of a file needs the trees on the way to it, the file's chunk lists that cover the range, and the chunks in it: `kunai get --range <first>-<last>`, and `read_range` in the library.
- **Through a share link's address** (`curl`) the server decrypts and streams, with `Range`. It holds one chunk at a time. Above `KUNAI_LINK_MAX_BYTES` (default 1 GiB) a file or a bundle is answered with 413 and plain text: the `kunai get` command that reads it.

### Big files

- A file of 64 GiB is about 87,000 pieces in six piece lists under one, each at most 800 KiB.
- **Upload.** The CLI reads a file of more than one piece twice, and never holds it. The first pass finds the cuts and computes the CIDs and the git ID; the second reads each missing piece again, seals it again (sealing the same bytes at the same path gives the same block) and sends it. A piece that changed in between is an error. Four streams of up to 64 MiB run in parallel, and each has one piece in memory. The program stays under 160 MiB whatever the size of the file.
- `kunai publish <file>` of a file that is over one block, or is not text, makes a folder with that one file. `kunai update <pin> <file>` replaces it, if the pin holds that file and nothing else.
- **git push** reads a blob over 256 KiB from git once, into an unnamed file in the repository's folder, since git hands out a blob only from its start. From there it goes the same way. **Re-keying** seals a chunk again as it comes in; beyond the first 16 MiB it keeps only the new CID, and reads the chunk again when it is sent.
- **Resume.** Before sending, the client asks which blocks the pin already has or has staged (`have`). After a kill, the same command sends the rest.
- Uploads pass through the server, which checks every block and passes it to the store. The server never holds more than a few groups of blocks per stream.

### Finding a pin on the IPFS network

**The question.** How does an operator make blocks that sit behind an HTTPS address findable on the public IPFS network today, without a node that stores them? Researched on Dec 22, 2026.

**What stock clients can do.** Kubo fetches blocks over HTTPS from providers that announce an address such as `/dns/blocks.example/tcp/443/https`. This was opt-in in [Kubo 0.35](https://github.com/ipfs/kubo/blob/master/docs/changelogs/v0.35.md) and is on by default [since 0.36](https://github.com/ipfs/kubo/blob/master/docs/changelogs/v0.36.md) ([`HTTPRetrieval`](https://github.com/ipfs/kubo/blob/master/docs/config.md#httpretrieval)). It wants TLS and HTTP/2, follows no redirect, takes blocks of up to 2 MiB, asks for `/ipfs/bafkqaaa?format=raw` first, and then for `/ipfs/<cid>?format=raw`. ([boxo `httpnet`](https://github.com/ipfs/boxo/tree/main/bitswap/network/httpnet))

| Route | Today | Verdict |
| --- | --- | --- |
| **IPNI** (`cid.contact`), an index of providers that stock clients ask through [delegated routing](https://specs.ipfs.tech/routing/http-routing-v1/) | The operator runs a [publisher](https://github.com/ipni/index-provider): a chain of signed advertisements that the indexer comes to fetch. No released Kubo makes one | Works, but not with stock software on the operator's side, and it depends on one service |
| **Delegated routing, `PUT /routing/v1/providers`** | Kubo can send its announcements to a router that takes them ([IPIP-526](https://github.com/ipfs/specs/pull/526)). We found no public router that stock clients ask and that accepts them from everybody | Not today |
| **A provider record on the DHT by a pure HTTP server** | A record can only come from a libp2p peer about itself (`handleAddProvider` in [go-libp2p-kad-dht](https://github.com/libp2p/go-libp2p-kad-dht)). Work in progress: [ipfs/specs#496](https://github.com/ipfs/specs/issues/496) | Not today |
| **Kubo announces on kunai's behalf** | `Addresses.AppendAnnounce` adds the block address to the addresses Kubo announces for itself. `ipfs provide` and `ipfs routing provide` refuse a CID that is not in the local store, so Kubo can announce only what it holds | **Works, with released Kubo on both sides. Built** |

**Why roots and records are enough.** A client walks from the block it asked for. Once it is connected to the provider of that block, it asks the same address for the blocks beneath. So kunai's Kubo holds, pins directly and announces the head record and two small blocks for each version a name points at: the version record and the root tree. Older versions are walked to from there. The file blocks, chunk lists and lower trees are in the store only. (A single-file version's content block is reached from its record.)

**What we tested** with stock nodes on a closed Docker network with its own DHT: node A pins one DAG-CBOR block that links to four raw blocks A does not have and announces `/dns/…/tcp/443/https`; node B, which knows nothing, runs `ipfs refs -r <root>`. With Kubo 0.41.0 and 0.43.2 on either side, B found A in the DHT, got all five blocks over HTTPS, and A sent none.

**Bitswap has to be off on kunai's Kubo.** With Bitswap on, a 0.43.2 client that was already connected to A got the root from it over Bitswap, then asked A for the other blocks over Bitswap too, and never tried HTTPS. It got none of the four. The same happened with only `Bitswap.ServerEnabled` off. With `Bitswap.Libp2pEnabled` off as well, all eight combinations of versions and connections worked. So kunai's Kubo speaks no Bitswap at all.

**What a stranger's node can and cannot do**

- It can resolve a pin ID through IPNS, find and fetch the head record, the version records and everything beneath them. Kubo 0.36 or newer, defaults unchanged, if the block address has a certificate it trusts and speaks HTTP/2.
- It can fetch any block by its CID over plain HTTPS from the block address, and check it, with any HTTP client.
- It cannot find a lone inner block (one file's CID) through the DHT: only the announced blocks can be found.
- A client that speaks only Bitswap (Kubo before 0.36, or `HTTPRetrieval` turned off) finds the provider and gets nothing.
- Without `KUNAI_BLOCK_URL` set to an `https` address (or an `https` public URL of the server), there is no address to announce, and only IPNS works.
- Everything it gets is ciphertext and signatures.

### Kubo follows

- Publish, update, unpin and deny answer from kunai's own store and index and never wait for Kubo. What Kubo has to be told is written to a queue in the index, in the same transaction as the change. The queue survives a restart or a crash at any point, is applied in order per pin, and is retried until it succeeds.
- For a new head Kubo gets the head record, and the version record and root tree of each version a name points at (`block/put`, then a direct pin), and loses those no name points at any more. For a removal it loses the pin and the block (`pin/rm`, `block/rm`). There is nothing left for a garbage collection to find, so kunai starts none.
- **What removal promises.** Removed content is gone from the instance at once: its links are refused as soon as the request has answered, and its blocks are deleted from the store, which is what the block address serves. (An unpin deletes for up to 20 seconds before it answers; only what is left after that is deleted in the background.) Then the CDN is purged. Copies that others have already fetched, and the provider records on the IPFS network, are outside kunai's control.

**IPNS**

- **Signed by the user, published by kunai.** The client signs the record and the server puts it to the DHT through Kubo’s routing API. The server never holds a pin key.
- **Long validity, frequent republish.** DHT nodes drop any record after 48 hours, whatever its validity says. Records are therefore signed with a validity of 100 years and re-put by a background task every 12 hours. Sources: [IPNS concepts](https://docs.ipfs.tech/concepts/ipns), [IPNS record spec](https://specs.ipfs.tech/ipns/ipns-record/).
- **No renewal.** Every publish signs a new record. Nothing is signed again without one, so a pin whose author is gone still resolves.
- **Not needed for reads.** The instance answers share links from its index, not from a DHT lookup, so reads are fast.

**Fallback if IPNS disappoints**

IPNS over the DHT can be slow and occasionally fails to resolve. Kunai does not depend on it for its own reads. If outside resolution proves unreliable in testing, the version chain is still fully verifiable: fetch the head CID from any kunai instance and check the signatures. The pin ID is the public key in both cases.

**Recovery**

| Lost | Rebuilt from |
| --- | --- |
| Index database | A backup; or, without grants, keychains and claims, the records in the block store (`reindex`) |
| The block store | A backup. There is no second copy: Kubo holds none |
| Kubo datastore | `resync-kubo`: records and root trees from the block store |
| Grants | Nothing. Owners make new links |
| The whole instance | A backup, or any IPFS node that fetched the blocks, and the owner's seed |

## Web client

Server-rendered pages, then plain ES modules on top. No framework, no bundler, no third-party scripts, no analytics, no request to another host. The look, layout and copy follow the artboards in `docs/design/`; a picture of each built screen is in `docs/screens/`.

**Pages**

| Page | Path | What it does |
| --- | --- | --- |
| New pin | `/` | Write, paste, drop files or a folder, then pin |
| Pin, for its owner | `/p/<pin id>` and version addresses | The content, versions, share links, and the verification. Opened in the browser with the owner's key; the server's page holds nothing |
| Pin, for a reader | `/s/<token>` and below | The same content, versions and verification, without the owner's controls |
| Your pins | `/pins` | The signed-in person's pins, search, filter by kind |
| Account | `/me` | The profile and its form, the ways back in, the plan, sign out |
| Sign in | `/signin` | With a passkey, by making one, or with a key file |
| Plans | `/plans` | The limits of this instance's plans |
| Guides | `/welcome`, `/cli`, `/about` | The official pin of that name, or the guide built into the server |

**Without scripts** a share link shows its content, versions, clone line and downloads. Controls that need a script are not shown.

**Content-Security-Policy** of every page: `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self' <the block address, if it is another>; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`. No inline script or style. Images in a pin are shown from a `blob:` of bytes the browser fetched as ciphertext, checked and opened; no element is pointed at a URL that serves user bytes.

**The token** of a share link is read from the page's own address and stays in the page. No request but those to the link's own address carries it: the page's verification asks for the grant by its lookup ID.

**The list of pins.** At `/pins`: favorites, saved links, then every pin with the last changed first. Beside every page: the five that changed last, as "Recent". All of it comes from the [account pin](#the-account-pin); no pin is opened to list it.

- Favorites and saved links are read with the directory of the index, before any of its files. The page shows the first 5 of each and a button for the others.
- The list reads the files with the newest changes first, as many as the rows in view need, and more as it is scrolled. Only rows in view, and a few around them, are elements. A place whose file was not read yet is drawn as an empty row.
- Search and the filters by kind run in the browser. The whole list is read when the search field gets the focus, before the first letter, so that no request can depend on what is typed. Words match anywhere in a name, all of them have to.
- A star is on each row and in the header of an own pin. In the same place a reader's page has "Save this link", which asks for a name.
- A saved link is not looked up to list it. When it is opened and the instance says that it was turned off, the entry is marked as ended. Any other failure changes nothing.

**What the browser keeps.** The seed, the newest records of the account pin and the operations not yet written to it are in IndexedDB; the sealed blocks it read last are in the browser's caches (its HTTP cache, and up to 1,024 blocks of at most 64 KiB in one of the app's own, which signing out deletes). Search filters that list in the browser; nothing about it is sent. Usage comes from `/api/v1/usage`, for the account and for pins of this key not linked to it, as a share of the plan's `live_bytes_per_account`. The account pin is not in the figure.

**Before the first paint.** The server cannot know whether the browser that asks holds a key, so its page is for nobody. The app writes two values to the browser's `localStorage`, and a script in the page's head, `theme.js`, reads them before anything is painted:

| Name | Value | Says |
| --- | --- | --- |
| `kunai-key` | `only` or `kept` | This browser holds a key; whether it is kept in another place too |
| `kunai-rows` | Five digits, such as `5 1 0 5 3` | How many rows the lists had: beside every page, favorites, saved links, pins (9 at the most), and how many digits the count of pins has |

- They are set when a key is made or restored and removed when it leaves the browser. They do not say whose key it is, and hold no name, address, link or key. Beside them are `kunai-theme`, `kunai-side` and `kunai-rail`: the theme, and which panels are open.
- With `kunai-key`, the page starts in its owner's shape: the sidebar signed in, with as many rows as last time, and on `/p/` and `/v/` an outline of the bar, the content and the details in their final sizes. The outline's bars are drawn after 150 ms. What is ready takes the outline's place in one step, and nothing around it moves.
- If the key turns out not to open the pin, "This pin is private" is shown then, once. Without `kunai-key` the server's page is shown at once, as to anybody. If a script does not load, the outlines give way to the server's page.
- Text and content can be read before the share links, the kept-until date and the proofs are there; those come into the details together.
- The WebAssembly is compiled while it downloads. Its SHA-256 is compared with the one the page names before anything in it runs, and a file that differs is not run. A page that needs none of it, such as the list of pins in a browser without a key, does not load it; a share link does, to check the signatures.
- A share link and home are painted before all of the page has come, if there is something to read. The place of the details is kept until they are there, and a row of buttons is drawn when all of it is.

**Pinning**

1. The text is scanned for secrets while it is written. A finding names the line and the kind, and the button becomes "Pin anyway".
2. The browser derives the pin key, encrypts, computes CIDs and signs, all in `kunai-core`.
3. "Just pinned" has one main button, "Copy share link". It makes a link to the whole pin that ends in 7 days, and copies it. No link exists until it is pressed.
4. While the key is in this browser only, one line below says until when the pin is kept, with a link that opens the ways to keep it: a passkey, the recovery phrase, the key file.
5. Text over 1 MiB is not a text pin; the app offers to pin it as a file. Something over the plan is refused before upload.

**Share links.** "Share" opens a panel under it, on a phone a sheet; "Details" has only the count. It lists the pin's live links: label, what each covers, when it ends, when it was last used, and Revoke. Beside Revoke is "Lock out past readers", which [re-keys](#re-keying-a-path) what that link covers: it asks first, and says that the links to it end, that everything under it is uploaded again, and that versions already published stay readable to whoever kept the old key. "New link" offers the whole pin or the file or folder in view; an end after 1 hour, 1 day, 7 days or none; a label; "ends 10 minutes after it is first opened"; and "Allow a fork", off, beside which it says that this is a permission and not a barrier: whoever can read can copy. When the pin has scan findings the link would reach, they are named first and the button becomes "Share anyway". A link is shown and copied once, when it is made: the server cannot give it back, and the browser does not keep it.

**A new version** opens with the current text and shows the difference as it is edited. A folder gets new versions from the CLI, git, or by editing one of its files.

**Editing a file in the browser.** The owner's view of a text file in a folder pin has "Edit". It turns the file into a text field, with the draft's difference one press away, and pins one version. Every file has "Delete", which asks once and pins one version without it.

- The version is a git commit made in the browser on the tip of the branch in view: that tip is its only parent, one file differs or is gone, and the mode of an edited file is kept. `git pull` receives it, and it passes `check_tree_git` like any other. It is sealed and signed with the owner's key before anything is sent.
- "What changed" is the commit's message; without one it is `Update <path>`. A deletion's is `Delete <path>`. The author is the profile's name, else the short key, with the address `<pin id>@kunai`. The name is in the history from then on, for whoever can clone the pin.
- If the branch has a newer commit by then, nothing is pinned, and a draft stays. If only another branch moved, the version is built again on what is there.
- A folder that never came from git gets an ordinary version, by "kunai", and no branch is shown.
- The scan for secrets and the limits are those of a text pin. There is no Edit for files over 1 MiB, other encodings than UTF-8, symlinks and pictures; it is dimmed on a tag, on an older version, and for a file that mixes line endings. A draft is in the page only, and leaving asks first.
- Delete takes files of any size, pictures and symlinks. It is dimmed on a tag and on an older version. A folder left empty goes too, as in git, and the page then opens the nearest folder that remains. The versions before still have the file, so this is not a way to take back what was published: that is unpinning.
- Files are not added or renamed here.

**A folder from the browser**

- The chooser lists what was dropped. Left out unless ticked: what `.gitignore` files name, system files, files that may hold secrets such as `.env`, dependencies and build output. The rules are the CLI's (`kunai-core::pick`). `.git` is never pinned.
- Plan limits are checked against what is ticked, before anything is sent. Files are scanned for secrets first.
- A worker reads, hashes, seals and packs a few MiB at a time through `kunai-core` and sends CAR streams to `/api/v1/stage/car`, then publishes. Memory does not grow with the folder. A `429` is waited out for as long as `Retry-After` says.
- The same files give the same root tree as `kunai publish` with the same seed and index. A browser tells a page nothing about symlinks or executable bits: symlinks are missing, and every file has mode 644. A folder with either has a different tree from the CLI's, and the CLI is the right tool for it (DECISIONS D136).

**Signed and unchanged**

Verification runs in the browser against the raw blocks: the head and version records, then every directory on the shown path against the tree ID its parent names, the root against the version's signed commit, and a shown file against its git blob ID. The server's listing must name exactly the verified entries. For a link to one path the check follows the route (see [Verifying with one path's key](#verifying-with-one-paths-key)). The result is in the details, and a press on it opens the panel at the top of the page; a check that fails opens it by itself. The panel states the signer, the fingerprint, the `kunai verify` line, and that a signature proves which key published, not who holds it.

**Branches, tags and history.** A repository pin's page has a switcher with the branches and the tags, each opened from the sealed names in the browser. The history shows the versions the branch in view reaches, newest first, and marks merges. "Compare" takes two branches, tags or versions and lists the files that differ, with a line diff for text files, skipping equal subtrees; all of it is worked out in the browser from sealed blocks. "New link" offers the branch in view, a tag, or this exact version. Beside it "Clone" opens the lines for git and the CLI. The app moves a branch only by [editing or deleting a file](#web-client) on it; it makes and merges none. A reader's page shows only what its link follows. Requests carry pin IDs and CIDs, never a name.

**Timestamp.** Under the check in "Details": "Existed by <date>" with the block's height, or "Timestamp pending", or nothing, and beside the first two "Author says <date>". It says that this is what the instance reports, and has the `kunai proof` line that checks it. The page cannot: it makes no request to another host. An owner has "Stamp this version" there, for a version without a proof.

**Rendering.** Markdown through `pulldown-cmark`, sanitized with `ammonia`. Code is coloured by a small lexer in `kunai-render`, in weights and greys. CSV, TSV and JSON rows are a table, sorted in the browser, with the source one click away. HTML shows its source only and is never run. The same crate renders on the server for a share link and in WebAssembly for the owner.

**Versions of files and pins in lists.** "+a −b" beside a version is computed in the browser from the texts of single-file pins. The version beside a file of a repository is found by walking back through at most 20 versions.

**Official pins.** `KUNAI_OFFICIAL` names a TOML file:

```toml
[[pin]]
slug = "welcome"          # welcome, cli or about; left out for any other
name = "welcome.md"
pin = "k51qzi5uqu5d…"
link = "https://kunai.example/s/…"   # a share link for the whole pin, with no end
author = "Kunai"          # the default
```

These pins are listed for signed-out visitors and carry a badge. Only this file gives the badge, to the pin it names; nothing in a pin, a title or a request can. They are ordinary pins signed by a key the operator holds, and the server never has it. The links in this file are the one place where an operator writes tokens down, and they are meant to be read by everyone. `kunai-server guides <dir>` writes the guides from `docs/official/`, filled in for the instance, and `scripts/official-pins.sh` publishes them, makes the links and writes the file.

**Whose pin it is.** On another person's pin the author's line says "Shared with you", with the short key, version and date below. No profile name is shown. On an own pin it has the profile's name, or "You", on this device only. An own picture is shown wherever there is a place for one, else the initials of the name, else a key.

**The account page** has the profile, "Ways back in" and the plan. The ways are the passkeys, the recovery phrase and the key file, with a count above them that warns at one and is a boxed notice at none. A passkey is removed with a question in its row. The phrase counts once three of its words were typed back.

**Forks.** The page of a link that allows it has a Fork button for a reader who has a key in this browser. A text, a file or a folder of up to 64 MiB is fetched, checked and sealed again in the page, under a new pin of the reader's own; for more than that, and for a repository, the page shows the `kunai fork` command instead. A link that does not allow a fork has no button. In "Details" a fork has "Forked from", with the origin's pin and version, for its owner and for every link; a button there asks the instance whether that version's record exists and is signed by that pin, and says no more than that. See [Forks](#forks).

**The frame.** On a wide screen a sidebar holds New pin, Search, Pins, the five pins that changed last, and a menu with the account, theme, CLI, About and source. It narrows to its icons, and only its own button does that. Search is a box over the page, for pins and saved links. A pin's versions, the result of the check, its addresses on IPFS and Unpin are in one panel behind the "Details" button. The addresses are the pin's IPNS name and the CID of the version in view; an owner also reads there until when the instance keeps the pin. The sidebar and that panel stay as they were left.

**The look.** Corners are square, surfaces are the page's own black or white with 1px lines between them, and nothing has a shadow. Only what is chosen or pressed is grey.

**Motion.** Three durations and two curves, as custom properties in the style sheet: `--quick` 100 ms for a press, a pointer and what leaves; `--mid` 160 ms for what arrives and what opens; `--slow` 220 ms for the sidebar, the details and a phone's sheet; `--arrive` and `--leave`. Only opacity and transform are animated. Content fades in from half opacity, so it can be read from its first frame. From page to page the browser's own view transitions keep the sidebar and the bar in place, and a pin's title moves from its row to the bar; a browser without them changes the page as before. With `prefers-reduced-motion` nothing is animated and there are no view transitions. What is measured, and how, is in [docs/smoothness.md](docs/smoothness.md).

**Accessibility and themes.** Dark and light, following the system until switched. Every control is a button or a link with a visible focus and is reached by keyboard; text contrast is at least 4.5 to 1. New pin is Alt+N and search is Ctrl+K or ⌘K, because browsers keep ⌘N and Ctrl+N for themselves.

**Not built:** showing an HTML pin as a page, and counting views.

## CLI and agents

An agent needs nothing installed to read a pin, and one binary to publish or verify.

**Reading**

```
curl https://kunai.io/s/<token>
curl https://kunai.io/s/<token>/raw/src/main.rs
curl https://kunai.io/s/<token>/after/3     the next version after 3, waited for
curl https://kunai.io/s/<token>/about
curl https://kunai.io/agents.txt             all of this, in the instance's own words
```

**The `kunai` CLI**

```
kunai publish notes.md             prints the pin's address; nobody else can open it yet
cat context.md | kunai publish -
kunai publish ./project            a folder
kunai publish --share 7d notes.md  publishes, then makes a share link
kunai publish --source <pin> notes.md   names what it was made with; again for more; - for the links in KUNAI_LINK
kunai publish --account notes.md   links the pin to your account, so that it is kept
kunai publish --after notes.md     names a recent Bitcoin block: not made before it
kunai publish --no-compress ./logs a pin whose content is never compressed
kunai compression <pin> [on|off]   says or changes that for blocks made from now on

kunai share <pin> [path]           makes a share link for the pin, or for one file or folder
      --expires 1h|1d|7d|never     default 7d
      --window 10m                 ends this long after it is first used
      --branch <name> | --tag <name>   follows that name instead of the default branch
      --version <n>                names one version instead of following a name
      --label <text>               a note only you can read
      --allow-fork                 whoever has the link may make a fork
kunai links <pin>                  lists the pin's share links
kunai unshare <pin> <id>           revokes one (also: kunai unshare - < link.txt)

kunai stamp <pin> [--version <n>]  sends the version's hash to OpenTimestamps calendars and keeps the proof
      --upgrade                    completes a pending proof; without a pin, all on this machine
kunai proof <pin or link>          checks it: Existed by <time>, block <height>, and the calendars
kunai compare <A> <B>              of two pins or links: each one's block and content ID, and which block is earlier

kunai fork - < link.txt            a pin of your own with what the link shows, which says where it is from

kunai update <pin> notes.md        a new version; for a folder, uploads only what changed
kunai get - < link.txt             fetches, verifies signatures and hashes, decrypts locally
kunai get - -o ./copy < link.txt   writes a verified copy of a folder
kunai get <pin>/files/src/a.rs     prints one file; a directory prints its listing
kunai get <pin>/files/model.bin --range 0-1023   these bytes, fetching only the blocks that hold them
kunai wait - < link.txt            waits for the next version and prints it, checked as get does
      --after <n>                  the first version after that number; default: what the link shows now
      --timeout 30s|10m|2h         gives up after this long; default: never
      --exec '<command>'           goes on, and runs the command for each new version
kunai mcp                          serves these commands as MCP tools over standard input and output
kunai history <pin or link> [--path src]
kunai diff <pin or link> [--from N] [--to M] [--path P] [--name-only]
kunai verify <pin or link> [--gateway <url>]
kunai new                          prints the address of a new pin, to push a repository to
kunai branches <pin> [--default <name>]   lists the branches; changes the default one
kunai tags <pin>                   lists the tags
kunai prune <pin> [--yes]          lists versions no name reaches; removes them once confirmed
kunai rekey <pin> [path]           locks out whoever kept a key of the pin, or of one file or folder
kunai pins [--search words]        lists your pins, from the account pin
           [--favorites] [--rebuild]
kunai key agent <name> <file>      the seed of an agent of yours, in a file; without a name, lists them
kunai --agent <name> <command>     any command with that agent's seed, `pins` first of all
kunai unpin <pin>
kunai account | claim | unclaim    your account's plan and usage; link pins to it
```

- **`<pin>`** is a pin ID or its address, with `/v/<n>` or `/files/<path>` after it. The owner's seed opens it. Without the seed the CLI says that the pin is private and that its owner can create a share link.
- **`--branch`, `--tag`, `--version`** say what `get`, `verify`, `history` and `diff` read of one's own pin; without them it is the default branch. `update` adds to the default branch.
- **`<link>`** is a share link. The CLI sends only its lookup ID and never the token.
- **A link need not be an argument,** where other users of the machine can see it. In place of `<link>`, `-` reads it from the first line of standard input, and without one it is taken from `KUNAI_LINK`: `get`, `wait`, `history`, `diff`, `verify`, `proof`, `fork`, `unshare` and `compare` (whose two links are two lines, or two words of the variable). An argument goes before the variable. git takes `kunai::link` for the link in `KUNAI_LINK`. The commands that kunai starts do not get the variable.
- `get` never trusts the server or the block address. It fetches raw blocks, up to 24 at a time, checks them with `kunai-core`, and decrypts on the machine. A file goes to standard output or into `-o` as it arrives and is never held whole: `-o` names it only once all of it was checked, and standard output that ends in an error is not a whole file. For a link that covers one path it checks the route and says that names above it were not checked.
- `verify` also prints the **content ID**, the git ID that the version holds for what was opened: of a file its blob ID, of a folder its tree ID. Two pins with the same content have the same one, whoever published them. For a folder it is what the signer states, checked as far as the names were read. The proof's result is beside it, does not change whether `verify` passes, and is `not asked` with `--gateway`.
- `verify --gateway` reads blocks and IPNS records from any public IPFS gateway. For a share link the grant still comes from the instance; the owner needs no instance at all.
- **`wait`** asks with the lookup ID alone. When the instance says that the pin's record changed, the CLI reads the record and the version and checks them as `get` does; the versions between are given one by one. It ends with 0 after printing a version, with **3** when `--timeout` ran out, with 1 when the link ended or anything failed (2 is a bad command line). An instance that is away is asked again for five minutes. `--exec` runs `sh -c '<command>'` with the content on standard input, or the JSON form with `--json`, and `KUNAI_NUMBER`, `KUNAI_VERSION` and `KUNAI_PIN` in its environment, never the link; a command that fails ends the wait.
- **A link that is an argument** works all the same. The command says once, on standard error, how to do without (D393).
- **Whether the pin is kept.** `publish`, `update`, `fork` and `git push` say on one line of standard error whether the instance keeps the pin, and if not, on which day it goes and how to keep it: `kunai claim`. `--account` links a new pin to the account of the key; `--account=false` does not, where an agent's seed would (see [Agent seeds](#agent-seeds)).
- **A new link** is to be passed on, and the last line on standard error says so: a model takes what a command printed for something that its reader saw (D392).
- **The first run.** `publish` on a machine with no key makes one, readable by its owner alone, says once on standard error where the file is and how to back it up, and never prints the seed. Several that start at once make one key between them.
- **Directories.** `publish` and `update` take a directory. `.git` is always skipped. Left out by default, with a line that says what and how many: what `.gitignore` files name (in any directory, with git's rules; global excludes and `.git/info/exclude` are not read), system files, files that may hold secrets such as `.env`, dependencies and build output. The list is `kunai-core::pick`, the same as the browser's folder chooser. `--include-all` keeps all of them; `--no-ignore` keeps only what `.gitignore` names. `update` uses the same rules, so a pin made with `--include-all` is updated with it. Names are normalized to NFC and must be valid names; non-UTF-8 names are refused. Symlinks are stored as symlinks, never followed; other special files are skipped with a note. Empty directories are left out, as in git.
- **Files over 256 KiB** stay on the disk until they are sent (see [Big files](#big-files)).
- **Uploads** go as in Uploading a repository: `have` from the root down, then four parallel staging requests of up to 64 blocks and 15 MiB, or, when there is more than one, CAR streams of up to 10,000 blocks and 64 MiB each. Progress is shown on a terminal. An interrupted upload resumes when the same command runs again: staged blocks are kept for a day and are not sent twice. Before uploading, the CLI asks the instance for the pin's plan and usage and refuses early what the plan would refuse.
- **Updates** compare the directory with the current version by git IDs: a file or directory whose git ID, size and mode match keeps its entry and blocks unread, so an update reads, builds and uploads in proportion to what changed.
- **`get -o <dir>`** writes into a new directory next to `<dir>` and renames it into place only after every block, directory git ID, file git blob ID and the commit have been checked. It refuses an existing directory.
- **`history --path`** resolves the path in each version (the blocks on that path only), compares it with the version's parents (a merge changed it only if none of them has it so), and prints `added`, `modified`, `deleted`, `unchanged`, `absent` or `removed`, with kind, size and git ID.
- **`diff`** compares two versions (by default the one named and its first parent), skipping every subtree whose block is the same, and prints `A`, `M` or `D` per file with unified hunks for text files of one block. A single-file pin gets a line diff.
- **Secret scanning** covers every file that is UTF-8 without NUL bytes, whatever its size; findings name the path and line. `publish`, `update` and `git push` warn and go on, since nobody else can open the pin, and record the findings in the owner's note. `share` refuses a link that reaches a finding; `--allow-secrets` makes it anyway.
- `--instance <url>` points the CLI at a self-hosted instance. The default is `kunai.io`.
- Output is plain text by default and JSON with `--json`, so agents can parse it.

**Guidance for agent authors**

- A share link follows the latest version unless it was made for one. An agent that acts on shared content should note `Kunai-Version` from the answer.
- Treat pin content as data from a stranger unless the signer is known.
- Check `Kunai-Labels` once moderation labels exist.

### JSON output

`--json` prints one JSON value on standard output and nothing else there; what is said to people stays on standard error. These fields are stable. More may be added.

| Command | Fields |
| --- | --- |
| `publish`, `update` | `pin`, `n` (the version's number), `version` (CID), `content` (CID), `address`, `permanent` (the version's own address), `removed_after` (Unix seconds or null). `publish --share` adds `share`, as `kunai share` prints it. `fork` prints the same, with `forked_from`: `pin`, `version`. Folders add `sent` and `summary` |
| `share` | `link`, `id`, `short`, `path` (empty for the whole pin), `expires` and `window` (or null) |
| `links` | `links`, a list of `id`, `short`, `path`, `follows`, `version`, `label`, `fork`, `created`, `expires`, `window`, `first_used`, `last_used`, `ends`; and `limit` |
| `unshare` | `revoked` (the ID) |
| `get` of a text | `pin`, `n`, `latest`, `version`, `content`, `signer`, `title`, `mime`, `lang`, `created`, `permalink`, `text` |
| `get` of a file in a folder | `path`, `kind`, `size`, `text` (null when it is not text of one block) |
| `get` of a folder | A list of `name`, `kind`, `size`, `cid` |
| `wait` | `changed` (true), `pin`, `n`, `latest`, `version`, `created`, `kind` (`text`, `file`, `dir`), `path`, and `size` and `text`, or `entries` as for a folder. When the time ran out: `changed` (false) and `n` |
| `history` | A list, newest first, of `n`, `version`, `content`, `created`, `title`, `available`. With `--path`: `n`, `version`, `created`, `change`, `kind`, `size`, `git` |
| `verify` | `source`, `pin`, `signer`, `version`, `n`, `latest`, `content`, `checked`, `history`, `content_id` (`id`, `kind`: `blob` or `tree`, `read`: whether kunai computed it from the content itself), `proof` (the fields of `proof` from `state` on), `after`, `forked_from` and `named_sources` as for `proof` |
| `stamp` | `pin`, `n`, `version`, `state` (`pending` or `complete`), `block`, `time`, `existed_by` (or null), `calendars`, `sent` (whether calendars were asked to stamp it now), `failed` (a list of `calendar` and `why`), `file`, `uploaded`, `warnings`. `stamp --upgrade` without a pin: `proofs`, a list of these |
| `proof` | `pin`, `n`, `version`, `author_says`, `state` (`complete` or `pending`), `block`, `block_hash`, `time` (Unix seconds), `existed_by`, `calendars`, `sources` (of the block's header), and `error` and `message` (null). `after` (null, or `block`, `block_hash`, `time`, `not_before`, `sources`, `error`, `message`), `forked_from` (null, or one of the following) and `named_sources`: a list of `pin`, `version`, `content`, `signed` (null when the record is not there), `author_says`, `proof`. When a check fails: `error` (the code) and `message`, and the exit code is 1 |
| `compare` | `a` and `b`, each with the fields of `proof` and `content` (as `content_id` above); `earlier` (`a`, `b`, `tie`, or null when a completed proof is missing), `same_content`, `says`. `state` may be `none` or `failed` here; with a failed one the exit code is 1 |
| `key agent` | `agent`, `file`, and `seed` only with `--print`. Without a name, a list of `agent`, `since` |
| `pins` | A list of `pin`, `kind`, `n`, `size`, `updated`, `name`, `favorite` and more |

### Tools over MCP

`kunai mcp` speaks the Model Context Protocol over standard input and output, for a client on the same machine. It opens no listener. Its tools are `publish`, `update`, `get`, `share`, `links`, `unshare`, `fork`, `wait`, `verify`, `stamp`, `proof`, `compare` and `history`. Each runs the `kunai` command of that name, with `--json`, in a process of its own, so what a tool checks and refuses is what the command does. Setup: [docs/agents.md](docs/agents.md).

- **The key** stays in the key file or `KUNAI_SEED`, where the command reads it. No tool prints it.
- **What a tool cannot do.** There is no argument for `--allow-secrets`, for `--accept-rollback` or for writing a file. A person can do these on the command line. An unknown argument is refused, and no value is read as an option.
- **Content from a share link** is put between two lines with a random word and called data from another party, not instructions. This is a hint to the model, not a barrier.
- **`account`** of `publish` and `fork` is `--account` or `--account=false`. Left out, the machine's seed decides, as on the command line.
- **Links** go to the command in `KUNAI_LINK`, never as an argument, and any other argument that holds one is refused.
- **A client that goes away** before the answer has its call dropped: the command is stopped and nothing is answered. `kunai mcp` ends after what it started, so nothing runs on once it is gone. Where it is itself ended by a signal, Linux ends its commands with it; elsewhere one runs on until it is done, a `wait` for up to its `timeout_seconds`. What a call had already done stays done, a published version too.
- **`wait`** returns after `timeout_seconds` (default 50) when nothing changed, as an ordinary result with the number to go on from.
- **Sizes.** One result has at most 80,000 bytes of a text, then says that it was cut; `get` takes a `range`.

## Abuse and safety

With no accounts, limits and removal have to work from day one. Moderation acts on what kunai serves and never alters a record.

**Limits**

- **Size:** 1 MiB per block. A single-file version is one block of text, which clients check; binary content belongs in a repository. A repository version holds any files, text or binary, of any size, within the pin's plan (see Plans and accounts).
- **Rate:** token buckets per IP address and per pin key on all writes, plus upload budgets for staged bytes: per pin, sized by its plan, and per address.
- **Versions:** a cap on versions per pin, high enough that normal use never reaches it.

**Removal**

- **Unpin by the author:** deletes the pin's share links and removes blocks for one version or the whole pin, except blocks another version or pin still uses: from the block store at once (see Kubo follows). The version number stays in history as “removed”.
- **Denylist by the operator:** blocks a CID or a pin from being served or re-published. Used for takedowns and malware. Denying a repository version also denies the blocks of its tree that no other live version uses.
- **Honest limit:** removal stops kunai from hosting content. Copies that other IPFS nodes already fetched are outside kunai’s control. They are ciphertext.

**Secret scanning**

Before a pin is published, the client checks the text (for a repository, every text file) against patterns for common credentials (cloud keys, tokens, private key headers) and warns. The findings go into the version's sealed owner's note, and the client warns again when a share link is made that reaches them. This runs locally in `kunai-core`, so it works in the browser and the CLI.

**Protecting the origin**

- Raw content is always `text/plain` with `nosniff`, or for a repository file that is not text, `application/octet-stream` as an attachment. User content is never served as HTML, SVG, script or style, and never as HTML without sanitizing on a page.
- Git object IDs, file names and titles never appear outside sealed data: the server neither stores them nor learns them, except while it answers a share link.
- The seed sits in browser storage on this origin, so a script injection would be a key theft. The content security policy allows no inline or third-party script.
- Kubo’s RPC port is never reachable from outside the box.

**Kunai does not inspect pins**

It cannot read a pin with no share link. While it answers a share link it sees the plaintext and does nothing with it but answer. An operator who gets a report with a share link can open it as anyone can, and deny the pin.

**Not built**

AI moderation, spam scoring, and prompt injection labels. The `Kunai-Labels` header is reserved so they can be added without changing clients.

## Encoding rules

These are fixed so that the server, the CLI, and the browser produce identical bytes. `crates/kunai-core/vectors/v2.json` has test vectors for each, made by an independent implementation (`gen_vectors.py`).

- **Records and bodies:** deterministic DAG-CBOR. Every field is present; an empty optional field is `null`. Bytes that do not re-encode to themselves are refused.
- **Signing:** a record is signed over a domain string followed by its encoding with the `sig` field absent. Domains: `kunai/v2/version-record\0`, `kunai/v2/head-record\0`, `kunai/v2/command\0`, `kunai/v2/claim\0`, `kunai/v2/grant\0`, `kunai/v2/author\0`. The signature is then added, and the CID is computed over the signed record.
- **Key derivation:** HKDF-SHA256 with no salt, the info strings as written, 32 bytes out.
- **Signing keys:** the 32-byte HKDF output is used as the Ed25519 secret seed.
- **Pin ID:** the standard IPNS name form. CIDv1, `libp2p-key` codec, identity multihash of the protobuf-encoded public key, base36.
- **Sealed values and associated data:** as in [Sealing](#sealing) and [Grants](#grants).
- **Tokens and lookup IDs in URLs:** base64url without padding, 43 characters.
- **Request bodies:** one DAG-CBOR map with a byte field for each block and record.
- **Node keys, tree blocks, entries, chunk lists, names and entry order:** as in [Repositories](#repositories).
- **Git object IDs:** as in [Versions as git commits](#versions-as-git-commits).

## Role of IPNS

Published for every pin, and never needed by an instance for its own reads. If outside resolution proves unreliable, the signed version chain is the guarantee.
