# Decisions

Every place the spec was silent, wrong, or could not work as written, and what
was done instead. Each entry: what the spec said, what was done, and why.

## Process

### D1. Source of SPEC.md
- **Spec / instructions:** build from `SPEC.md` in this repo.
- **Done:** the repository `tpae/kunai` was empty. `SPEC.md` is the
  "Kunai v1 technical spec" (Dec 20, 2026) that was uploaded to the session,
  committed unchanged.

### D2. Crate versions
- **Spec:** a list of likely crates; pin versions at build time.
- **Done:** checked crates.io on 2026-12-20 and used the current major of each:
  `ed25519-dalek` 3.0, `chacha20poly1305` 0.11, `hkdf` 0.13, `sha2` 0.11,
  `getrandom` 0.4, `serde_ipld_dagcbor` 0.7, `ipld-core` 0.4 (which re-exports
  `cid` 0.11 and `multihash` 0.19), `base64` 0.23, `similar` 3, `reqwest` 0.13.
  All of `kunai-core`'s dependencies build for `wasm32-unknown-unknown`
  (`getrandom` needs its `wasm_js` feature there).

### D3. No `rust-ipns`; in-house IPNS encoder
- **Spec:** `rust-ipns`, or a small in-house encoder if it does not build for wasm32.
- **Done:** an in-house encoder and verifier, `kunai-core/src/ipns.rs` (~250 lines).
- **Why:** `rust-ipns` 0.9 pulls in `libp2p-identity` with RSA, secp256k1 and
  ECDSA by default, `chrono`, and an older `serde_ipld_dagcbor` (0.6), so a
  second Ed25519 and CBOR stack would ship in the browser bundle. The record
  format is short. The encoder is checked against an independent Python
  encoder (test vectors) and against Kubo, which resolves the records.

### D4. `regex-lite` for secret scanning
- **Spec:** silent.
- **Done:** `regex-lite` instead of `regex`, to keep the WASM module small.
  The patterns need nothing `regex-lite` lacks.

### D5. A separate exit-test tool
- **Spec:** milestone 1 is "kunai-core and a script that publishes a private
  pin to a local Kubo node", with no server.
- **Done:** `tools/exit-test` (binary `kunai-exit-test`), driven by
  `scripts/m1-offline.sh` (offline, run) and `scripts/exit-test.sh` (public
  gateways, not run). It talks to Kubo's RPC and to any trustless gateway
  directly. It is a test tool, not part of the product.

## Encoding rules

### D6. Null, never absent
- **Spec:** "deterministic DAG-CBOR" but does not say whether an empty
  optional field (`prev`, `meta`, `enc`, `author`, `generation`, `keys`) is
  left out or encoded as null.
- **Done:** every field is always present; empty optional fields are `null`.
  The only field ever absent is `sig`, and only in the bytes that are signed.

### D7. Strict, canonical decoding
- **Spec:** silent.
- **Done:** a record is accepted only if it re-encodes to exactly the same
  bytes. This rejects non-canonical encodings and unknown fields, so a CID
  always names one meaning. Kubo's `dag/get` → `dag/put` round trip returns
  the same CID for kunai's records, which confirms the encoding is canonical.

### D8. Domain-separated signatures
- **Spec:** "a record is signed over its deterministic DAG-CBOR encoding with
  the `sig` field absent."
- **Done:** the signed message is a domain string followed by that encoding:
  `kunai/v1/version-record\0`, `kunai/v1/head-record\0`, `kunai/v1/command\0`.
- **Why:** one pin key signs version records, head records, unpin commands
  and IPNS records. The prefix makes it impossible for a signature on one
  kind to verify as another. IPNS already does this (`ipns-signature:`).

### D9. Purpose tags in associated data, and metadata's associated data
- **Spec:** content AD = pin key ‖ version (u64 BE); wrapped-key AD = pin key
  ‖ epoch (u64 BE). Metadata is "encrypted with the same key" but its AD is
  not given.
- **Problem:** content and metadata share a key. With the same AD, a metadata
  ciphertext could be swapped in as content and would decrypt. Content n=3 and
  wrapped key epoch=3 would also have identical AD.
- **Done:**
  - content: `kunai/v1/content` ‖ pin key ‖ n (u64 BE)
  - metadata: `kunai/v1/meta` ‖ pin key ‖ n (u64 BE)
  - wrapped key: `kunai/v1/wrap` ‖ pin key ‖ epoch (u64 BE) ‖ generation (u64 BE)
- Generation is in the wrapped-key AD so a wrapped key cannot be moved
  between head records of different generations.

### D10. Wrapped keys are a list, not a map
- **Spec:** head `keys` is a "map from epoch to that epoch's content key".
- **Problem:** DAG-CBOR map keys must be strings.
- **Done:** `keys` is a list of `{epoch, key}`, required to list epochs
  0, 1, … in order.

### D11. Epoch equals generation
- **Spec:** an epoch "increases each time links are revoked"; the link key
  has a generation that starts at 0. Their relationship is not stated.
- **Done:** they move together: generation g's head starts epoch g. New
  versions use epoch = current generation. A revoke wraps epochs 0..=g under
  link key g.

### D12. Metadata fields
- **Spec:** `meta` = "title, media type, language hint".
- **Done:** `{title: text|null, mime: "text/markdown"|"text/plain", lang: text|null}`.

### D13. Text only
- **Spec:** "1 MiB per version, text only. Binary content is rejected."
- **Done:** text means valid UTF-8 with no NUL bytes. The 1 MiB cap is on the
  stored block, so a private pin's plaintext limit is 1 MiB − 40 bytes (nonce
  and tag). Records are capped at 64 KiB.

### D14. IPNS validity is 100 years, not one
- **Spec:** sign with a validity of one year; refresh whenever the author
  publishes or opens "your pins".
- **Problem:** only the author can re-sign. A CLI-only author, anyone who
  never opens "your pins", or anyone who loses the seed would see outside IPNS
  resolution die after a year, even though kunai keeps republishing.
- **Done:** records are signed valid for 100 years with a 5-minute TTL. The
  48-hour DHT limit is handled by the 12-hour republish of the same signed
  record. No quiet re-signing is needed, so "your pins" does not post every
  pin at once (which would also link them).

### D15. IPNS records carry V1 and V2 signatures
- **Spec:** "a standard IPNS record".
- **Done:** V1+V2 compatible records (protobuf fields 1–6 plus `data` and
  `signatureV2`), like Kubo's default, so older resolvers accept them too.
  Verification uses V2 and requires the V1 fields to match the signed data.

### D16. Unpin command target
- **Spec:** the command carries "the operation, the pin ID, the target, and a
  timestamp".
- **Done:** `{schema, op: "unpin", pin, target: version-record CID | null, ts, sig}`.
  Null means the whole pin.

## Findings from testing against Kubo

### D17. Kubo's offline `routing/put` does not validate IPNS records
- Running Kubo 0.41 `--offline`, `routing/put` stores a record with a
  corrupted signature, or one signed by another key, without an error.
  Kubo's **resolver** does validate: such records never resolve, while valid
  ones do. So "Kubo accepts the IPNS record as valid" is tested by resolving
  it (`name/resolve` and the gateway's `?format=ipns-record`), and the
  negative tests check that bad records do not resolve.
- The kunai server verifies every IPNS record itself before handing it to
  Kubo, so this does not matter in production.

## Server and CLI (milestone 3)

### D18. SQLite through `rusqlite`, not `sqlx`
- **Spec:** SQLite through `sqlx` (a suggestion).
- **Done:** `rusqlite` 0.44 with the bundled SQLite, behind a mutex. One box,
  short queries, no async driver needed, and no build-time database for
  `sqlx`'s checked queries. `u64` columns need rusqlite's `fallible_uint` feature.

### D19. The server enforces the current epoch for new private versions
- **Spec:** every version is encrypted with "the content key of the epoch it
  was published in".
- **Done:** a private version is accepted only if its `enc.epoch` equals the
  head's current generation. Otherwise a client could keep publishing under a
  pre-revocation key, and "versions published after it are out of reach"
  would not hold.

### D20. Cache rules, and why negotiated URLs are not shared-cacheable
- **Spec:** permanent links and public blocks immutable; latest links short
  and purged on publish; keyed requests `no-store`; page or raw chosen by
  `Accept` on the same URL.
- **Problem:** Cloudflare ignores `Vary: Accept` on standard plans, so caching
  a negotiated URL lets a browser receive raw text or `curl` receive HTML.
- **Done:**
  - any request carrying `?k=`: `no-store`, always (pages, raw and alias redirects);
  - negotiated URLs (`/p/…`, `/p/…/v/n`, `/v/…`): `private, max-age=60`, `Vary: Accept`;
  - `/raw` of a fixed version (`/v/<cid>/raw`, `/p/<id>/v/<n>/raw`) and
    `/api/v1/blocks/<cid>`: `public, max-age=31536000, immutable`;
  - `/p/<id>/raw`: `public, max-age=30`;
  - `/api/v1/pins/<id>` and `/api/v1/ipns/<id>`: `public, max-age=5`;
  - errors: `no-store`.
  Cloudflare purge (latest URLs on publish; removed URLs on unpin and deny) is
  implemented but **untested** (no Cloudflare account): set `KUNAI_CF_ZONE` and
  `KUNAI_CF_TOKEN`.

### D21. Superseded head records are always unpinned
- **Spec:** on revoke, "the server pins [the new head] and unpins the old head record".
- **Done:** every new head (publish or revoke) unpins and deletes the
  previous one. Only the current head record is hosted, so the wrapped keys of
  earlier generations are not handed out by kunai after a revoke.

### D22. What unpin removes
- **Spec:** unpin "removes blocks from R2 and Kubo for one version or the
  whole pin. The version number stays in history as removed."
- **Done:**
  - one version: only its **content** block is removed. The signed version
    record stays so `prev` can still be walked and verified; history marks the
    version as removed and its links return 410;
  - the whole pin: every block, the stored IPNS record and its aliases are
    removed, the republisher stops, links return 410. A removed pin cannot be
    published to again (409/410), so its key cannot be reused on this instance.
  - Public titles stay in the version record of an unpinned version. They were
    signed into it; removing them would break the chain.
- Unpinning also runs Kubo's `block/rm`, so the node stops providing it.

### D23. Pin index allocation across devices
- **Spec:** the keychain stores "the next pin index"; nothing prevents two
  devices from deriving the same index.
- **Done:** a client takes the next local index, checks
  `GET /api/v1/pins/<id>` (404 means free) and publishes. The server refuses
  version 1 for a pin that already exists (409), and the client moves to the
  next index. Two devices racing therefore cannot both own one pin; at worst
  an index is skipped. The CLI keeps its counter in `~/.config/kunai/state.json`
  and finds the index of a pin it owns by deriving up to 4096 past it.

### D24. Status codes
- 201 new pin; 200 new version, idempotent repeat, or revoke.
- 409 conflict: stale `prev`, non-increasing `seq`, or version 1 of an
  existing pin. The body's `current` names the head to rebase on.
- 403 private content without a key, or with a key that does not open it.
- 410 removed by its author. 451 denylisted. 429 rate limited.
- 503 if a block cannot be pinned in Kubo (nothing is indexed).

### D25. IPNS put failures do not fail a publish
- **Spec:** the server publishes the IPNS record on publish.
- **Done:** blocks must be pinned or the publish fails. A failed `routing/put`
  (for example, an empty DHT routing table right after start) is logged and
  left to the 12-hour republisher; kunai serves latest links from its index anyway.

### D26. Denylist mechanics
- **Spec:** the operator can block a CID or a pin from being served or re-published.
- **Done:** `kunai-server deny <pin|cid> [--reason]`, `allow`, `denylist`.
  Denying also unpins from Kubo (so the IPFS network stops fetching it from
  this node) and skips the pin in the republisher. `KUNAI_DENY_PURGE=1` also
  deletes the blocks from the block store. Denied content returns 451.

### D27. Recovery commands
- **Spec:** a recovery table (index from blocks, bucket from Kubo, Kubo from
  the bucket).
- **Done:** `kunai-server reindex`, `restore-store`, `resync-kubo`. The latest
  signed IPNS record of each pin is also written to the block store as
  `ipns/<pin id>`, which is what `reindex` starts from. All three are covered by
  `scripts/m3-e2e.sh`.

### D28. Short aliases
- **Spec:** instance-local alias that redirects to the latest link.
- **Done:** `POST /api/v1/alias {"pin": "<id>"}` returns a random base36 alias
  (anyone can alias any live pin; it reveals nothing that the pin ID does not).
  The redirect carries the query string over, so `/s/<alias>?k=<key>` works and
  is `no-store`; browsers carry a `#k=` fragment across redirects themselves.
  The server never stores a key with an alias.

### D29. Unpin command clock window
- **Spec:** "the timestamp is within five minutes".
- **Done:** within five minutes either side of the server clock.

### D30. Kubo version
- **Spec:** Kubo 0.39 or newer.
- **Done:** tests use `ipfs/kubo:v0.41.0` (Docker Hub), run with `--offline`.

## Milestone 4: WASM and passkeys

### D31. Passkey keychain endpoints (the spec leaves these undesigned)
- **Spec:** the seed is stored on the server encrypted under a key derived
  from a passkey's PRF output; the endpoints are not specified.
- **Done:** one resource, `/api/v1/keychain`, with no accounts and no server
  sessions. The server never verifies a WebAuthn assertion: the passkey's
  job is to produce the PRF output, and possession of that output is proved
  with a signature.
  - The browser asks the passkey for PRF with salt `kunai/v1/keychain`, and
    derives two keys from the output with HKDF-SHA256: a wrap key (info
    `kunai/v1/keychain/wrap`) and an Ed25519 auth key (info
    `kunai/v1/keychain/auth`).
  - The keychain plaintext (seed and the next free index) is sealed with
    XChaCha20-Poly1305 under the wrap key, AD `kunai/v1/keychain`‖credential id.
  - `PUT` takes a DAG-CBOR `KeychainPut {schema, credential, auth_key, data,
    version, ts, sig}`, signed with the auth key over domain
    `kunai/v1/keychain-put\0`. The first write for a credential id fixes its
    auth key (trust on first write). Later writes must be signed by that key
    and carry `version = stored + 1` (compare-and-swap; 409 otherwise).
  - `GET` carries `Kunai-Credential`, `Kunai-Time` and `Kunai-Signature`
    (signature over `kunai/v1/keychain-get\0`‖ts as u64 BE‖credential id).
    The time must be within 300 seconds of the server clock. A wrong
    signature and an unknown credential both return 401, so the endpoint does
    not reveal which credential ids exist.
  - Both are rate-limited per IP and are `no-store`.
- **Why:** the server stores only ciphertext plus a public key, so it never
  holds the seed or anything that decrypts it. Without the signature on GET
  anyone who learned a credential id could download the ciphertext to attack
  offline; with it, they also need the PRF output.
- **Limitation:** trust on first write means that whoever first writes a
  credential id owns that slot. Credential ids are random and chosen by the
  authenticator, so squatting one in advance needs the id, which only leaks
  after the passkey is used here. Not tested beyond the browser listed in
  REPORT.md.

### D32. The keychain is written once; new devices find pins by scanning
- **Spec:** "your pins" are found from the keychain.
- **Done:** the keychain is written when the passkey is created and not on
  every publish. A device that restores from a passkey probes
  `GET /api/v1/pins/<id>` for indices 0, 1, 2, … and stops after 20 unused
  indices in a row (`GAP_LIMIT`). Unpinned pins still count as used, so the
  scan steps over them.
- **Why:** writing the keychain on every publish would need the passkey
  (a user prompt) on every publish, which the spec does not want. The cost:
  the server sees a burst of lookups for pin IDs from one IP, which links
  those pins to one person for an observer of server logs. The spec already
  concedes that the operator can link pins through the IPs that publish them.
  If someone leaves a gap of more than 20 unused indices (only possible through
  the CLI's `--index`), the restore will not find pins past the gap; the CLI can
  still reach them.

### D33. Browser storage of the seed
- **Spec:** the seed stays in the browser.
- **Done:** IndexedDB (`kunai` database), with `navigator.storage.persist()`
  requested. Safari can still evict it after seven days without a visit,
  which is why the UI asks for a passkey or a seed export before the second
  pin. (That prompt is milestone 5 work; at the end of milestone 4 the passkey
  is offered only on `/me`.) The seed export is the CLI's text format, so
  `kunai key import` reads it.

### D34. WASM build and parity
- **Done:** `crates/kunai-wasm` wraps kunai-core with wasm-bindgen 0.2.130.
  `scripts/build-web.sh` builds it and runs wasm-bindgen into
  `crates/kunai-server/static/`, and the generated files are committed so the
  server builds without the wasm toolchain. The core vectors run under wasm32
  with `wasm-bindgen-test` (`cargo test -p kunai-core --target
  wasm32-unknown-unknown --test vectors`), which proves the browser computes
  the same bytes, CIDs and signatures as the native build.
- **Why commit the generated files:** a self-hoster should not need
  wasm-bindgen-cli at exactly the right version to build the server.

### D35. Browser glue is plain ES modules
- **Spec:** small JavaScript glue only.
- **Done:** `static/kunai.js` (IndexedDB, fetch, WebAuthn, clipboard) and
  `static/app.js` (page controllers) without a bundler. Every cryptographic
  operation, every record, every CID, and every verification happens in WASM.
  The CSP is `script-src 'self' 'wasm-unsafe-eval'`. The browser test fails
  on any console error, which includes CSP violations. It ignores two kinds
  that the test causes on purpose: WebAuthn's NotAllowedError and 404s from
  pin-index probing.

### D36. Milestone gates
- **Done:** `scripts/verify.sh 1|2|3|4|all` runs every check for a milestone
  under `set -euo pipefail`, and a milestone is not done until its gate
  passes. Re-running the gates after milestone 4 found and fixed:
  `scripts/m1-offline.sh` and `scripts/exit-test.sh` still built a package
  named `kunai-exit-test`, which had been folded into `kunai-tools`, so both
  failed; the keychain GET returned 404 rather than 401 for an unknown
  credential, which revealed which credential ids exist; and the browser test
  was flaky because it read the page before it rendered (0 failures in 10 runs
  after the fix).

### D37. IPNS measurement tool: what was checked, and changes from checking it
- **Spec:** measure how long outside resolution takes and how often it fails
  over a week of republishing.
- **Not done here:** the measurement itself. It needs a public IP and the
  public IPFS network (see `scripts/README.md`).
- **Done:** `scripts/m2-check.sh` runs the tool against a fake gateway with
  known faults and requires its CSV to agree with the fake's own log of what
  it served. Writing that check found four problems with the tool, all fixed
  before any real data exists:
  - Propagation was measured only by the regular rounds (every 15 minutes),
    so an update read as about 0 s or about 15 min. Follow-up probes now run
    at 10 s to 30 min after each update.
  - Regular rounds paused during the follow-ups, so freshness was measured
    only after propagation had finished; a slow gateway looked 100% fresh.
    The rounds now keep their schedule.
  - Probes ran one at a time (a bad round could outlast the interval). They
    now run in parallel across resolvers, sequentially within one resolver.
  - Failed publishes were not counted, and errors were grouped by URL rather
    than by cause.
- The CSV format changed (millisecond timestamps, a `kind` column); `summary`
  rejects files from the old format rather than misreading them.
