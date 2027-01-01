# Protocol

The formats of kunai, exactly: records, encoding, keys, encryption, share links and timestamps. This is protocol 2. Another implementation can be written from this page;
`crates/kunai-core/vectors` has reference vectors for it, with a second implementation in Python that shares no code with `kunai-core`.

**Status.** The format is a candidate for v1. It changes only by [additions](#rules-for-additions), unless the outside review of its cryptography, which has not happened yet, finds
something that has to change before ([open questions](threat-model.md#open-questions-about-the-cryptography)).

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

There are several numbers, and each counts something else. **v1 is the name of this set of them,** once it has been reviewed and is frozen:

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

A pin is a git repository of one owner: versions with any number of parents, and names (branches, tags, any other ref) that point at them. A pin whose records are of schema 2 is the same thing with one branch, `refs/heads/main`.

### Schema 3

| Record | Schema 2 | Schema 3 |
| --- | --- | --- |
| Version record | `n` is the place in a line; `prev` is version `n − 1`; `parents` is null | The same fields. `prev` is the first parent (null for a commit without one, whatever its `n`), `parents` the others in git's order, null when there are none; a parent may repeat, as git allows. `n` is an arrival number |
| Head record | `{schema, pin, seq, head, sig}` | Has `names` too |
| Grant | `body` is `{key, epoch, name, route}` | `body` has `follow` and `ref` too |

Everything signed under schema 2 stays valid and is read as it was; nothing is signed again. The first change to an old pin puts a schema 3 head on top of its schema 2 versions. After that an instance refuses a schema 2 head for the pin. Domains and derivations of schema 2 stay as they are, since the schema is inside what is signed; new ones begin with `kunai/v3/`. Request bodies, commands, claims, tree blocks and chunk lists have not changed and stay at schema 2.

### Schema 4, the v1 candidate

Clients write schema 4. Every record of schema 2 and 3 stays valid for ever, as it was signed: nothing is signed or sealed again, one pin may hold versions of all three, and a reader takes all three.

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
- **Reserved names**, which nothing writes yet: `writers` (who else may write a pin), `moves` (a pin that has moved to another key) and `rc` (the commitment to a recovery key). They keep room for changing a seed and for a key that writes one pin, see [Known limitations](threat-model.md#known-limitations). A record that uses one has it in `ext` and names it in `crit`; in `ext` alone it is malformed.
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

**Announced to IPFS:** the head record, and the version record and root tree of each version in `refs`. Not older versions, and not what is only `kept`. A node that found a tip asks the same provider for the tip's `prev` and `parents`, over HTTPS (see [Finding a pin](architecture.md#finding-a-pin-on-the-ipfs-network)), and so walks the history.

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

**Entry order.** Entries are in strictly increasing order of the bytes of their UTF-8 names. Git's own order is applied only when computing a git tree ID.

**Large directories.** A directory whose tree block would exceed 1 MiB is split into `part` entries under an index block (recursively, if the index itself is too large). A block holds only parts or no parts. A part is named by the first name in its block, its size is the sum of its entries, its git ID is zero. Verifiers accept any split whose parts are in order and named by their first entry. Builders split at content-defined points: after a name whose SHA-256 begins with a zero byte and then a byte below 64, or before an entry that would take the part over 768 KiB of encoded entries, links and tags. Adding a name therefore rewrites one or two parts, not the directory.

**Single-file pins as trees.** A single-file pin is, for git and for tree views, a tree holding one file named `pin.<ext>` with mode `100644`. The extension follows from the language and never changes: markdown `md`, text `txt`, rust `rs`, python `py`, javascript `js`, typescript `ts`, go `go`, json `json`, yaml `yaml`, toml `toml`, shell `sh`, html `html`, css `css`, sql `sql`, diff `diff`, c `c`, cpp `cpp`, java `java`, ruby `rb`; anything else `txt`. The language is `markdown` when `mime` is `text/markdown`, else `lang`, else `text`.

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
- Renaming or moving a directory changes the keys of everything under it, so its blocks are sealed again. Equal files at different paths have different blocks. That is the price of a key per path (measured in [performance.md](performance.md)).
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

**What a random nonce seals commits to its key** in a record of schema 4. The key above is not used as it is. With `HKDF-SHA256(key, info = kunai/v4/commit ‖ nonce ‖ associated data)`, 64 bytes, the first 32 are the commitment `C` and the last 32 the key that XChaCha20-Poly1305 seals under, with the same nonce and associated data. The value is nonce (24) ‖ `C` (32) ‖ ciphertext and tag. A reader computes both again, compares `C` in constant time, and only then opens. A value that opens under two keys, to two texts, would need a collision of SHA-256. In records of schema 2 and 3 the value is nonce ‖ ciphertext and tag, under the key itself, and is still read so: the schema, which is signed, says which.

The deterministic nonce is the first 24 bytes of HMAC-SHA256(nonce key, AD ‖ plaintext), where the nonce key is HMAC-SHA256(sealing key, `kunai/v2/nonce-key`). Equal plaintexts at one path under one epoch therefore have equal blocks; nothing else repeats a nonce. A reader computes the nonce again from what it opened and refuses a block that has another: the cipher does not commit to its key, and without this check an owner could make one block that opens to different texts under two keys. The associated data holds no version number, so an unchanged file keeps its block; hash links from the signed record fix where each block sits.

**What ciphertext shows.** Anyone who can fetch a pin's blocks sees the shape of its tree: how many entries each directory has, the sealed sizes, and, from links and tags, which entries stayed the same from one version to the next. It shows no name, git ID, mode, title or byte of content.

### Compression

(Layout 4.) The text of a file block and the entries of a tree block are compressed before they are sealed, each block on its own.

- **Form.** The sealed plaintext is the byte 1, then one zstd frame (RFC 8878): level 9, window as zstd chooses it for the size, content size in the frame, no checksum, no dictionary ID, with [`zstd-1.dict`](../crates/kunai-core/src/words/zstd-1.dict) as its raw-content dictionary. It is sealed under the `kunai/v4/…` label of its kind.
- **Only when smaller.** If the form is not smaller than the text, the text itself is sealed under its `kunai/v2/…` label, exactly as before layout 4. A block that does not compress is therefore the same block in both layouts. A text of 262,144 bytes or more is tried first at level 1, without the dictionary: if that frame and the byte 1 are not smaller than the text, the text is sealed as it is and level 9 is not asked. This saves large files that are compressed already most of the work, and decides which block comes out, so it is part of the rule.
- **Which it is** follows from the label that opens it. Labels are authenticated and not visible, so nobody without the key can tell. Who knows the size of the text, from the entry or the list of pieces, need not try: a block of that size plus 40 bytes is not compressed, and is opened under `v2` only, as a compressed one is shorter. Otherwise a reader tries `v4` first. A link, a submodule's commit, `enc.meta`, `enc.own` and grants are never compressed.
- **Reading.** Exactly one frame, whose stated size is at most 1 MiB and is what comes out, and nothing after it. A reader refuses all else, so one block opens to at most 1 MiB. A byte range opens only the blocks that hold it.
- **The cap** of 1,048,536 bytes stays one on the plaintext of a block. A directory is split by the size of its entries before compression, so where parts begin does not depend on how well they compress.
- **The same input gives the same block** on every machine and release: zstd 1.6.0 at a pinned version and one level, single-threaded, with a dictionary that is part of this protocol. `vectors/v4.json` fixes what comes out, native and as WebAssembly. A reader does not need any of this: it accepts every valid frame. If a later kunai compressed differently, all data would stay readable, but whoever seals an unchanged file again would get another block. `kunai update` and `git push` do not: they compare git IDs and keep the entry, block and all, of what did not change. What seals everything again would upload it again: a re-key, which does so anyway; a cut upload that a newer kunai goes on with; and a builder that does not look at the version before. That is why another version, level or dictionary needs a decision, new vectors and a new form byte.
- **The switch.** The owner's note has `plain: true` when the owner turned compression off for the pin (`kunai publish --no-compress`, `kunai compression <pin> off`). Blocks are then sealed as before layout 4. It counts for new blocks only. Every client of the owner reads it before it builds a version. An account pin is never compressed, since its texts are padded to hide their sizes.

What sizes tell when content is compressed is in [the threat model](threat-model.md#compression).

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

For each checked block the server records what it adds up to (kind; files, bytes and largest file below it), so a later version is checked without reading its unchanged parts. A chunk list must have the one shape its `size` allows (see [Limits](#limits)): the right number of links, all to chunks or all to lists, each list below of the size its place gives it. So a file of any size is checked from its lists and the sizes of its blocks, and no chunk or piece is read.

### Storing a repository

The index keeps one row per block per pin (`held`) with a count of what keeps the block inside that pin:

- one for each live version whose content or root tree it is;
- one for each link to it from another block the pin holds (a tree block's links, a chunk list's chunks), counted with repeats;
- one for a version record (kept until the whole pin is unpinned, so the history stays walkable) or the current head record.

Publishing a version adds rows for its new blocks, one count on each link of a new block, and one on the root: the writes follow the change. Unpinning a version takes one count off its root; a block whose count reaches zero takes one off each of its links, and so on down. A block is deleted from the block store once no pin holds or stages it; Kubo never has one, but for records and root trees (see [Kubo follows](architecture.md#kubo-follows)). This release work is queued in the index and runs in bounded steps, for up to 20 seconds before the unpin answers and any rest in the background, so it survives a restart. A block shared by two pins, or by two versions of one pin, stays while either uses it. The head record a publish replaces is refused as soon as the publish answers and deleted in the background, within a minute.

After the publish has answered, Kubo gets the head record and the record and root tree of each version a name points at, each pinned directly. It gets no other block of the repository. When no name points at a version any more, or it is unpinned, its blocks leave Kubo.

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
- **The text says that it is an agent's:** `kunai-seed-v1:…#agent`. The mark is no part of the key, and every reader of a seed takes the text with it or without. A machine that uses such a seed, and an owner who uses `--agent`, links each new pin to the account of that seed before anything of the pin is sent, so that it is kept (see [Plans and accounts](architecture.md#plans-and-accounts)). `--account=false` does not. If the instance starts no more accounts for that address today (`new_accounts`), the pin is published without one, and the command says so. The instance learns that the agent's pins belong together, as with any account.
- **Nothing the instance is sent or stores ties the agent to its owner:** no name, no common key, no claim. What it can see is what it sees of anybody: from which address requests come, and when. An owner who opens an agent's pins does it from their own address.
- **This cannot be taken back for pins the agent already made.** Whoever has the seed can read, change and remove them. The owner can re-key them, which shuts out who had their links and not who has the seed, and can stop handing the seed out. An owner who has to be sure publishes the content again as a pin of their own.

**Where the seed lives**

- **Browser, first use:** generated on first publish and stored in IndexedDB. The UI labels this state “saved on this device only”.
- **CLI and agents:** a key file at `~/.config/kunai/seed` with mode 0600, or the `KUNAI_SEED` variable.
- **Export:** the seed can be downloaded as a file at any time.
- **Recovery phrase:** the seed as 24 words, by the encoding of BIP 39 with its English list: the 256 bits and the first 8 of their SHA-256, eleven bits a word. It is the seed itself; BIP 39's further step to a wallet's seed is not used. `kunai key new` offers it with a new key and `kunai key phrase` shows it later; three words are asked for. The app signs in with one and makes none.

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

**It is not the account key.** Claims and usage are signed by the profile key, which is what an instance knows an account by. The account pin has a key of its own, and clients never claim it for the account. If the two were one key, a claimed pin's account would be the ID of a pin, and the instance could read off whose account pin it is. Clients claim the account pin **for itself**: its claim names its own pin key as the account. That keeps it where an instance removes pins without an account, or takes none ([plans.md](plans.md)). The instance learns that this pin is somebody's account pin, and not whose.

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
| `<link>`, `Accept: text/html` without `text/markdown` | The app's page |
| `<link>` or `<link>/files/<path>`, from a program that draws previews of links (by its `User-Agent`) | One fixed page with a card, the same for every link. The link is not looked at and not used |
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

`GET /agents.txt` is plain text of under 80 lines that tells an agent how to read a link, check and wait for a change, and install the CLI, with the instance's own address in it. `GET /agents/skill.md` is the skill file for coding agents ([agents/SKILL.md](agents/SKILL.md)). Both are the same for everybody, name no pin, and may be cached for a day.

### Forks

A fork is a new pin under the reader's own key, made from what a share link shows. It says in sealed data what it is a fork of.

- **Allowing one.** `kunai share --allow-fork`, or `allow_fork` in the `share` tool set `fork` in the grant's sealed body. It is off by default, and `/about` answers it. **This is a permission and a record of it, not a barrier.** Whoever can read can copy; nothing here prevents that, and nothing can. What it does: kunai's own tools ask for it, and a fork they make says where it is from.
- **Making one.** `kunai fork <link>`, the `fork` tool, or the Fork button of the link's page. A text or a folder: the version that the link shows, sealed again under keys of the new pin. A repository: its history, as far as the link opens it, with the same commit IDs. `--no-history` takes the version alone. A link that does not allow it is refused with the advice to ask whoever sent it. A repository whose history the link does not open to its beginning (it was re-keyed) is refused and pointed to `--no-history`.
- **The app** neither makes forks nor says that a pin is one.
- **The origin** is `{pin, version}`, a public key and a version record's CID, never a link. It is in the metadata of every version of the fork and in the sealed names of its head, and clients write it on in each. A link to a path of the fork has it in its sealed body. So every reader of the fork finds it, from any version. kunai's tools always show it, and have no flag to leave it out.
- **What a reader can check of it** without a link to the origin: that the version's record exists, and that the origin's pin signed it; and by when it existed, if its proof can be fetched. Not what it holds, nor that the fork came from it: that is the word of whoever made the fork. The app does not ask.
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

**What is stamped** is the version record's CID: the SHA-256 digest in it, which is the hash of the signed record's bytes. A calendar does not get it. It gets `SHA-256(digest ‖ nonce)`, with 16 random bytes for each stamp, the same to every calendar of that stamp: no digest, name, title, pin ID, link or token. The nonce is the first step in the proof, so whoever has the proof can follow it, and nobody else can tell what was stamped. Proofs made before there was a nonce have no such step and stay valid.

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
3. `POST /api/v1/proofs/stamp` has the instance do it. The instance does the same with the calendars of its own list.
4. Nothing else stamps. Publishing does not.

**Completing one.** Bitcoin confirms within hours. The instance asks the calendars again about each pending proof it holds: after `KUNAI_STAMP_PAUSE_SECS` (30 minutes), then after twice as long each time, up to a day, and gives up after 60 tries, until its owner asks again. `kunai stamp <pin> --upgrade` does it from the machine, and `kunai stamp --upgrade` does it for every pending proof kept there. A pending proof proves nothing yet.

**What the instance checks.** An uploaded proof is untrusted. It has to be for a version of the pin that signed the request, within the limits, and name listed calendars only. One that names a Bitcoin block is `complete` only after the instance has compared it with a header that its own sources agree on; until then it is `pending`. A complete proof is not replaced by a pending one. This spares readers a look at bad proofs. It is not what they rely on.

#### Where a proof is

- **With the pin.** Each time the owner's client signs a head, it seals the complete proofs that the instance holds and the head does not name yet. Each goes into a raw block of its own, under the root key that its version is under, and the client gives those blocks to the instance (`POST /api/v1/aside`). `names.sealed.proofs` is then a list of `[version CID, block CID]`, in order of the versions, at most 4,000. The proof travels with the pin from then on: whoever has the head and the key finds it by its CID, wherever the pin's blocks are. Backups hold these blocks. `reindex` cannot see from the signed records that they are the pin's, so it takes that from the old index; with no old index they are lost, as grants are, and the client can stamp and give them again.
- **With the instance.** A proof that was completed since the last head is in the instance's index until the next one.
- **Who can read it.** Whoever has the root key reads the list and the blocks. The instance serves the proof of the version that a link shows, whatever the link covers, so the holder of a link to one file gets it too. A client asks the instance, looks among its own files, and then in the pin's head. The first proof that is complete and checks out counts.
- **What the instance learns** from the blocks: that these belong to the pin and to no version's tree. It knows that a version was stamped anyway, since it completed the proof.

**Reading one.** `GET /s/<token>/proof` answers the proof of the version that the link shows, or 404 `no_proof`; `/s/<token>/v/<n>/proof` that of another version. The type is `application/vnd.opentimestamps.v1`. Every answer to a link has the header `Kunai-Timestamp`: `none`, `pending`, or `complete; block=<height>; time=<Unix seconds>`. It is not about the signature, which every version has. A client that keeps the link to itself asks `GET /api/v1/grants/<lookup ID>/proof/<version CID>`. The owner asks with a signed command: `POST /api/v1/proofs/get` for one, `POST /api/v1/proofs/list` for what the instance holds of a pin. **Nobody else is told whether a version has a proof,** since that would say that it was shared, and when: `GET /api/v1/proofs/<anything>` is one 404 for all, and nothing is looked up for it. The block address never serves a proof. A proof goes with its version when that is removed.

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
