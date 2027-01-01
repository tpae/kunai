# Architecture

How kunai is put together: its parts, where content is stored, how it reaches the IPFS network, and what the web app does.
The formats are in [protocol.md](protocol.md), the HTTP interface in [http-api.md](http-api.md), the command line in [cli.md](cli.md), and who might attack what in [threat-model.md](threat-model.md).

## Summary

Kunai is a paste service where every pin is encrypted, immutable, signed by its author, and retrievable without kunai.

A pin is a piece of text (markdown, code, agent context) or a folder. Publishing a change creates a new version. Nothing is overwritten.

What kunai promises:

- **Only you hold the key.** Your pins are encrypted with a key only you hold. We can read one only while a share link for it exists, and only when that link is used.
- **It hasn’t changed.** A version’s ID is the hash of its signed record. Anyone who can open it can check the bytes.
- **Edits are visible.** Every version is signed by the pin’s key and linked to the one before it.
- **It outlives the server.** Ciphertext and signatures live on IPFS. Whoever holds a key can fetch, verify and decrypt them with no kunai server.
- **No account.** A pin is owned by a key the user holds. A passkey is optional.

There is one kind of pin and one kind of link. The API is the product. IPFS is the storage underneath it.

## The parts

Kunai is one Rust binary next to one Kubo node on a single box. A CDN such as Cloudflare in front as a cache, and object storage such as R2 as the block store, are optional.

```
   browser (WebAssembly)        kunai, git-remote-kunai        curl, agents
   seals, signs, verifies       seals, signs, verifies         reads share links
             |                            |                          |
             +----------------------------+--------------------------+
                                          | HTTPS
                                   CDN (optional)
                     records, links |            | blocks by hash
                                    v            v
   +--------------------------- one box ---+   +----------------------------+
   | kunai-server                          |   | block store                |
   |   index (SQLite): pins, grants,  -----+-->|   a directory, R2 or S3:   |
   |   limits, queue for Kubo              |   |   ciphertext and           |
   |       |                               |   |   signed records           |
   |       v RPC on localhost              |   +----------------------------+
   | Kubo: announces, publishes IPNS  <----+---> the public IPFS network
   +---------------------------------------+
```

Clients only speak HTTPS: to the server for records and links, to the block address for blocks. Kubo is the only part that talks to the IPFS network. It holds no content; it tells that network where the ciphertext is.

Kubo needs a box of its own, so the server runs beside it and talks to it over localhost. Self-hosting is then a single Compose file.

**Rust workspace**

| Crate | Role | Targets |
| --- | --- | --- |
| `kunai-core` | CIDs, signed records, encryption, key derivation, IPNS records, link parsing | native, wasm32 |
| `kunai-render` | Markdown and code to sanitized HTML | native, wasm32 |
| `kunai-server` | HTTP API, pages, storage, Kubo client, IPNS republisher, rate limits | native |
| `kunai-cli` | Publish, fetch, verify, history | native |
| `kunai-wasm`, `kunai-render-wasm`, `kunai-pick-wasm` | Thin `wasm-bindgen` wrappers for the browser, loaded when needed: core; render; what a folder leaves out (`kunai-core::pick` and the `.gitignore` matcher) | wasm32 |

`kunai-render` is used by the server and the browser. `tools/kunai-tools` holds two programs for measurements. One `kunai-core` is used by the server, the CLI, and the browser. Hash and signature parity is then a property of the build, not something three implementations have to agree on.

**Where Rust stops**

- **Editor and passkey calls are JavaScript.** The editor is a plain text area and WebAuthn is a browser API. Everything that touches bytes goes through WASM.
- **Kubo is Go.** A node of our own would be much more code to trust for no gain to a user.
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
- **Object storage:** the block store, and the only copy of content. A public address with the CDN in front serves blocks (see [The block address](#the-block-address)).
- **A CDN:** proxies HTTP to the box and caches ciphertext blocks, scripts and styles. It never caches an answer to a share link. It never sees libp2p traffic.

A single box is a single point of failure for writes. The owner's reads survive an outage through IPFS; share links do not, because grants live on the box.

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

**What must not be reachable.** Only `/ipfs/` and `/ipns/`. An S3 bucket policy can say so; a public address of an R2 bucket serves every object by name, so it needs the CDN rule in [self-hosting.md](self-hosting.md). `kunai-server check-block-url` tests the address from outside.

**Clients learn it** from the header `Kunai-Blocks` on every answer of the API; a page of the app has it as `data-blocks`. The CLI uses it only if it is `https`, or if the instance itself is plain `http`. It need not be trusted: every block is checked against its hash by whoever fetches it.

### Direct reads

- `kunai get`, `kunai verify`, `git clone` and `fetch`, and the app ask the server for the signed IPNS record, the version list and a link's grant. Everything else is a block, fetched from the block address, a bounded number at a time (16; 6 in a browser), checked and decrypted on the device.
- Where the block address is the server itself, the CLI may take a whole version as [one stream](http-api.md#one-stream-fetch) instead. Where it is not, it never does.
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

Blocks sit behind an HTTPS address, and no node stores them. This is how they can be found on the public IPFS network all the same. What is said of other software here was true in December 2026.

**What stock clients can do.** Kubo fetches blocks over HTTPS from providers that announce an address such as `/dns/blocks.example/tcp/443/https`. This was opt-in in [Kubo 0.35](https://github.com/ipfs/kubo/blob/master/docs/changelogs/v0.35.md) and is on by default [since 0.36](https://github.com/ipfs/kubo/blob/master/docs/changelogs/v0.36.md) ([`HTTPRetrieval`](https://github.com/ipfs/kubo/blob/master/docs/config.md#httpretrieval)). It wants TLS and HTTP/2, follows no redirect, takes blocks of up to 2 MiB, asks for `/ipfs/bafkqaaa?format=raw` first, and then for `/ipfs/<cid>?format=raw`. ([boxo `httpnet`](https://github.com/ipfs/boxo/tree/main/bitswap/network/httpnet))

| Route | What there is | Verdict |
| --- | --- | --- |
| **IPNI** (`cid.contact`), an index of providers that stock clients ask through [delegated routing](https://specs.ipfs.tech/routing/http-routing-v1/) | The operator runs a [publisher](https://github.com/ipni/index-provider): a chain of signed advertisements that the indexer comes to fetch. No released Kubo makes one | Works, but not with stock software on the operator's side, and it depends on one service |
| **Delegated routing, `PUT /routing/v1/providers`** | Kubo can send its announcements to a router that takes them ([IPIP-526](https://github.com/ipfs/specs/pull/526)). We found no public router that stock clients ask and that accepts them from everybody | Not today |
| **A provider record on the DHT by a pure HTTP server** | A record can only come from a libp2p peer about itself (`handleAddProvider` in [go-libp2p-kad-dht](https://github.com/libp2p/go-libp2p-kad-dht)). Work in progress: [ipfs/specs#496](https://github.com/ipfs/specs/issues/496) | Not today |
| **Kubo announces on kunai's behalf** | `Addresses.AppendAnnounce` adds the block address to the addresses Kubo announces for itself. `ipfs provide` and `ipfs routing provide` refuse a CID that is not in the local store, so Kubo can announce only what it holds | **Works, with released Kubo on both sides. This is what kunai does** |

**Why roots and records are enough.** A client walks from the block it asked for. Once it is connected to the provider of that block, it asks the same address for the blocks beneath. So kunai's Kubo holds, pins directly and announces the head record and two small blocks for each version a name points at: the version record and the root tree. Older versions are walked to from there. The file blocks, chunk lists and lower trees are in the store only. (A single-file version's content block is reached from its record.)

**What was tested**, by `scripts/stranger.sh` too, with stock nodes on a closed Docker network with its own DHT: node A pins one DAG-CBOR block that links to four raw blocks A does not have and announces `/dns/…/tcp/443/https`; node B, which knows nothing, runs `ipfs refs -r <root>`. With Kubo 0.41.0 and 0.43.2 on either side, B found A in the DHT, got all five blocks over HTTPS, and A sent none.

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

IPNS over the DHT can be slow and occasionally fails to resolve. Kunai does not depend on it for its own reads. If outside resolution is unreliable, the version chain is still fully verifiable: fetch the head CID from any kunai instance and check the signatures. The pin ID is the public key in both cases.

**Recovery**

| Lost | Rebuilt from |
| --- | --- |
| Index database | A backup; or, without grants, keychains and claims, the records in the block store (`reindex`) |
| The block store | A backup. There is no second copy: Kubo holds none |
| Kubo datastore | `resync-kubo`: records and root trees from the block store |
| Grants | Nothing. Owners make new links |
| The whole instance | A backup, or any IPFS node that fetched the blocks, and the owner's seed |

## Web client

Server-rendered pages, then plain ES modules on top. No framework, no bundler, no third-party scripts, no analytics, no request to another host. It is a small pastebin: put something in, press once, get a link; what comes back is easy to read. What only a few need is in the CLI and git: branches, comparing, editing single files of a folder, forks, timestamps, re-keying, link options.

**Pages**

| Page | Path | What it does |
| --- | --- | --- |
| New pin | `/` | Write, paste, drop files or a folder, press once: a link |
| Pin, for its owner | `/p/<pin id>` and version addresses | The content, its versions, its share links. Opened in the browser with the owner's key; the server's page holds nothing |
| Pin, for a reader | `/s/<token>` and below | The same content and versions, without the owner's controls |
| Your pins | `/pins` | The signed-in person's pins, with a filter by name |
| Account | `/me` | The ways back in, usage, sign out |
| Sign in | `/signin` | With a passkey, by making one, with a key file or a recovery phrase |
| Plans | `/plans` | The limits of this instance's plans |
| Guides | `/welcome`, `/cli`, `/about` | The official pin of that name, or the guide built into the server |

**Without scripts** a share link shows its content, versions and downloads. Controls that need a script are not shown.

**Content-Security-Policy** of every page: `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self' <the block address, if it is another>; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`. No inline script or style. Images in a pin are shown from a `blob:` of bytes the browser fetched as ciphertext, checked and opened; no element is pointed at a URL that serves user bytes.

**The token** of a share link is read from the page's own address and stays in the page. No request but those to the link's own address carries it: the page's verification asks for the grant by its lookup ID.

**The frame.** One bar at the top of every page, always in view: the logo, which starts a new pin, and the icons for your pins, the account and the theme; without a key, sign in instead of the first two. CLI, About, Source and the build are at the foot of the account and sign-in pages.

**Icons.** A control is an icon, and has its name for a screen reader (`aria-label`) and as a tooltip (`title`); the browser tests fail on one without. Words stay where a wrong guess could cost data or privacy: errors, the warning about secrets, the ways to sign in, reporting a link. What cannot be taken back asks in place: the button becomes a yes and a no, with the focus on no.

**The list of pins.** Every pin, the last changed first, from the [account pin](protocol.md#the-account-pin); no pin is opened to list it.

- The list reads the files of the index with the newest changes first, as many as the rows in view need, and more as it is scrolled. Only rows in view, and a few around them, are elements. A place whose file was not read yet is drawn as an empty row.
- The filter runs in the browser. The whole list is read when its field gets the focus, before the first letter, so that no request can depend on what is typed. Words match anywhere in a name, all of them have to.
- Links that were saved while the app still offered to are listed above the pins, and can be taken out. One is marked as ended when it is opened and the instance says that it was turned off; any other failure changes nothing.
- Favorites and the profile, which an account may hold from earlier, are not shown. The app keeps them as they are when it writes the list.

**What the browser keeps.** The seed, the newest records of the account pin and the operations not yet written to it are in IndexedDB; the sealed blocks it read last are in the browser's caches (its HTTP cache, and up to 1,024 blocks of at most 64 KiB in one of the app's own, which signing out deletes). Usage comes from `/api/v1/usage`, for the account and for pins of this key not linked to it, as a share of the plan's `live_bytes_per_account`. The account pin is not in the figure.

**Before the first paint.** The server cannot know whether the browser that asks holds a key, so its page is for nobody. The app writes two values to the browser's `localStorage`, and a script in the page's head, `theme.js`, reads them before anything is painted:

| Name | Value | Says |
| --- | --- | --- |
| `kunai-key` | `only` or `kept` | This browser holds a key; whether it is kept in another place too |
| `kunai-rows` | One digit | How many rows the list of pins had, 9 at the most |

- They are set when a key is made or restored and removed when it leaves the browser. They do not say whose key it is, and hold no name, address, link or key. Beside them is `kunai-theme`.
- With `kunai-key`, the page starts in its owner's shape: the bar signed in, on `/pins` an outline with as many rows as last time, on `/me`, `/p/` and `/v/` an outline of the content. The outline's bars are drawn after 150 ms. What is ready takes the outline's place in one step, and nothing around it moves.
- If the key turns out not to open the pin, "This pin is private" is shown then, once. Without `kunai-key` the server's page is shown at once, as to anybody. If a script does not load, the outlines give way to the server's page.
- Text and content can be read before the share links are there.
- The WebAssembly is compiled while it downloads. Its SHA-256 is compared with the one the page names before anything in it runs, and a file that differs is not run. A page that needs none of it, such as the list of pins in a browser without a key, does not load it; a share link does, to check the signatures.
- A share link and home are painted before all of the page has come, if there is something to read. A row of buttons is drawn when all of it is there.

**Pinning**

1. The text is scanned for secrets while it is written. A finding names the line and the kind, and the button waits until "Share anyway" was pressed. That counts for the pin and for its link.
2. The browser derives the pin key, encrypts, computes CIDs and signs, all in `kunai-core`.
3. When the pin has landed, the app makes a share link to all of it, shows it and copies it. How long the link works is chosen beside the button: 1 hour, 1 day, 7 days (as it stands) or no end. So a pin made here can be read by the instance [while that link lives](protocol.md#share-links); one made by the CLI cannot until it is shared.
4. "Copied" is said when it was. A browser may refuse after a long upload; the copy button has the focus then. If the pin landed and the link failed, only the link is tried again.
5. While the key is in this browser only, one line says until when the pin is kept, beside an icon that opens the ways to keep it: a passkey or the key file.
6. Text over 1 MiB is not a text pin; the app offers to pin it as a file. Something over the plan is refused before upload.

**A pin's page** is one bar and the content. The bar has the name, the size, a menu of versions if there are several, the result of the check, copy the text, download, and for a reader copy the link, for the owner a new version (texts only), delete and the share links. A folder shows its files, a path to go back by, and its README. A pin is deleted whole; one version is removed with `kunai unpin --version`.

**Share links.** The owner's link icon opens a panel under it with the links that work now: what each covers, when it ends, and a button that turns it off. A new one takes how long it works, and in a folder what it shows, all of it or the file or folder in view. It follows the newest version; made on the page of an older version or of a branch, it shows that version only, and the panel says so. When the pin has scan findings the link would reach, they are named first. A link is shown and copied once, when it is made: the server cannot give it back, and the browser does not keep it. Links made by the CLI with other options are listed, and turned off, like the others.

**A new version** opens with the current text. It makes no link: those there are follow it. A folder gets new versions from the CLI or git.

**A folder from the browser**

- The chooser lists what was dropped. Left out unless ticked: what `.gitignore` files name, system files, files that may hold secrets such as `.env`, dependencies and build output. The rules are the CLI's (`kunai-core::pick`). `.git` is never pinned.
- Plan limits are checked against what is ticked, before anything is sent. Files are scanned for secrets first.
- A worker reads, hashes, seals and packs a few MiB at a time through `kunai-core` and sends CAR streams to `/api/v1/stage/car`, then publishes. Memory does not grow with the folder. A `429` is waited out for as long as `Retry-After` says.
- The same files give the same root tree as `kunai publish` with the same seed and index. A browser tells a page nothing about symlinks or executable bits: symlinks are missing, and every file has mode 644. A folder with either has a different tree from the CLI's, and the CLI is the right tool for it.

**Signed and unchanged**

Verification runs in the browser against the raw blocks: the head and version records, then every directory on the shown path against the tree ID its parent names, the root against the version's signed commit, and a shown file against its git blob ID. The server's listing must name exactly the verified entries. For a link to one path the check follows the route (see [Verifying with one path's key](protocol.md#verifying-with-one-paths-key)). The result is a shield in the bar, with words for a screen reader and as a tooltip. A check that fails is said across the page, in words. `kunai verify` says who signed and shows the fingerprint; a signature proves which key published, not who holds it.

**Branches and tags.** A repository opens on its default branch. The app has no switcher, but an address that names a branch or a tag still opens it on the owner's devices (`/p/<pin>#@<branch>/<path>`), and keeps to it from folder to file; the versions listed are those the branch reaches. A reader's page shows what its link follows. Requests carry pin IDs and CIDs, never a name.

**Rendering.** Markdown through `pulldown-cmark`, sanitized with `ammonia`. Code is coloured by a small lexer in `kunai-render`, in weights and greys. CSV, TSV and JSON rows are a table, sorted in the browser, with the source one click away. HTML shows its source only and is never run. The same crate renders on the server for a share link and in WebAssembly for the owner.

**Official pins.** `KUNAI_OFFICIAL` names a TOML file:

```toml
[[pin]]
slug = "welcome"          # welcome, cli or about; left out for any other
name = "welcome.md"
pin = "k51qzi5uqu5d…"
link = "https://kunai.example/s/…"   # a share link for the whole pin, with no end
author = "Kunai"          # the default
```

These pins carry a badge. Only this file gives the badge, to the pin it names; nothing in a pin, a title or a request can. They are ordinary pins signed by a key the operator holds, and the server never has it. The links in this file are the one place where an operator writes tokens down, and they are meant to be read by everyone. `kunai-server guides <dir>` writes the guides from `docs/official/`, filled in for the instance, and `scripts/official-pins.sh` publishes them, makes the links and writes the file.

**The account page** has the ways back in and the plan. The ways are the passkeys, the recovery phrase and the key file, with a count above them that warns at one and is a boxed notice at none. A passkey is removed with a question in its row. A recovery phrase signs in; making one is `kunai key phrase`.

**The look.** Corners are square, surfaces are the page's own black or white with 1px lines between them, and nothing has a shadow. Only what is chosen or pressed is grey.

**Motion.** Three durations and two curves, as custom properties in the style sheet: `--quick` 100 ms for a press, a pointer and what leaves; `--mid` 160 ms for what arrives and what opens; `--slow` 220 ms for what has just landed, a title on its way and the bar of an upload; `--arrive` and `--leave`. Only opacity and transform are animated. Content fades in from half opacity, so it can be read from its first frame. From page to page the browser's own view transitions keep the bar in place, and a pin's title moves from its row to the bar; a browser without them changes the page as before. With `prefers-reduced-motion` nothing is animated and there are no view transitions. `scripts/smooth.sh` measures that nothing flickers or jumps while a page loads.

**Accessibility and themes.** Dark and light, following the system until switched. Every control is a button or a link with a visible focus and is reached by keyboard; text contrast is at least 4.5 to 1. New pin is Alt+N, because browsers keep ⌘N and Ctrl+N for themselves.

**Not built:** showing an HTML pin as a page, counting views, and the app in other languages.

## Plans and accounts

Limits are instance policy, set per plan in a configuration file. The shipped plans and the file format are in [plans.md](plans.md): `file_size`, `files_per_version`, `bytes_per_version`, `live_bytes_per_pin`, `live_bytes_per_account`, `upload_burst`, `upload_per_hour`, `grants_per_pin` and `fork_size`, each optional. `fork_size` is kept by the client: the instance is not told that an upload is a fork (see [Forks](protocol.md#forks)).

- **Accounts.** An account is the seed's profile key (`Seed::profile_key`), written like a pin ID. The server learns of it only through claims and the operator's plan assignments.
- **Claims.** `POST /api/v1/claim` with `ClaimBody {schema, claim}`. A `Claim {schema, op, origin, pin, account, ts, sig, account_sig}` is signed by the pin key (`sig`) and the account key (`account_sig`) over `kunai/v2/claim\0` followed by the claim's encoding without both signatures. `op` is `claim` (link) or `unclaim` (unlink); the origin must be this instance's and `ts` within five minutes. Linking is opt-in per pin and may come before the pin's first version. Unpinning a whole pin removes its claim. A claim or unclaim that changes the pin's plan is refused (403 `plan_limit`, naming the plan and the limit) unless everything the pin holds fits the new plan: its largest live file (`file_size`), its largest live version (`files_per_version`, `bytes_per_version`), what it stores (`live_bytes_per_pin`) and, when linking, the receiving account's total with it (`live_bytes_per_account`). An unclaim is checked against the default plan; a claim that moves a pin from one account to another is checked against the receiving account. A claim for a pin with no published version is not counted among the account's pins.
- **Which plan.** A linked pin has its account's plan; an unlinked pin, and an account the operator never assigned, has the default plan.
- **Usage.** `POST /api/v1/usage` with a `CommandBody` whose command (op `usage`, no target) is signed by a pin key or an account key. The answer gives the plan, its limits, the stored bytes and blocks (each block once per pin), the account's total over its linked pins, and which limits are exceeded. Responses are `no-store`.
- **Enforcement.** A publish that would go over a limit is refused with `403 plan_limit`, naming the limit, the plan, the allowed and the reached value. A pin over a live-bytes limit (after a downgrade, say) is read-only for new versions. Nothing is deleted because of a plan, and reads, unpins and unshares never check plans.

## Abuse and safety

Nobody has to register, so limits and removal do not depend on accounts. Moderation acts on what kunai serves and never alters a record.

**Limits**

- **Size:** 1 MiB per block. A single-file version is one block of text, which clients check; binary content belongs in a repository. A repository version holds any files, text or binary, of any size, within the pin's plan (see [Plans and accounts](#plans-and-accounts)).
- **Rate:** token buckets per IP address and per pin key on all writes, plus upload budgets for staged bytes: per pin, sized by its plan, and per address.
- **Versions:** a cap on versions per pin, high enough that normal use never reaches it.

**Removal**

- **Unpin by the author:** deletes the pin's share links and removes blocks for one version or the whole pin, except blocks another version or pin still uses: from the block store at once (see [Kubo follows](#kubo-follows)). The version number stays in history as “removed”.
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
