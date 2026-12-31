# Decisions

Every place the spec was silent, wrong, or could not work as written, and what
was done instead. Each entry: what the spec said, what was done, and why.

## Contents

What is in force today, one line for each decision and by subject, is in [docs/decisions-in-force.md](docs/decisions-in-force.md).
This file is the record: every entry stays, with its number, as it was written. An entry that a later one replaced says so in its
first line. "Iteration 1" is all before D71. The numbers D195 to D199 were never used.

- [Process](#process): D1 to D5
- [Encoding rules](#encoding-rules): D6 to D16
- [Findings from testing against Kubo](#findings-from-testing-against-kubo): D17
- [Server and CLI (milestone 3)](#server-and-cli-milestone-3): D18 to D30
- [Milestone 4: WASM and passkeys](#milestone-4-wasm-and-passkeys): D31 to D37
- [Milestone 5: web client](#milestone-5-web-client): D38 to D58
- [Review fixes (after milestone 7)](#review-fixes-after-milestone-7): D59 to D70
- [Iteration 2: repositories](#iteration-2-repositories): D71 to D96
- [Iteration 2, session 2: the git bridge](#iteration-2-session-2-the-git-bridge): D97 to D105
- [Iteration 2, session 3: bulk transfer and benchmarks](#iteration-2-session-3-bulk-transfer-and-benchmarks): D106 to D121
- [Iteration 2, session 4: Kubo off the request path](#iteration-2-session-4-kubo-off-the-request-path): D122 to D127
- [Iteration 2, session 5: the web app](#iteration-2-session-5-the-web-app): D128 to D142
- [Session 6: one kind of pin, one kind of link](#session-6-one-kind-of-pin-one-kind-of-link): D143 to D171
- [Iteration 2, session 7: the account pin](#iteration-2-session-7-the-account-pin): D172 to D194
- [Session 8: one block store](#session-8-one-block-store): D200 to D226
- [Session 9](#session-9): D227 to D265
- [Session 10: a pin is a whole git repository](#session-10-a-pin-is-a-whole-git-repository): D266 to D286
- [Session 11: gaps that need no server and no change of format](#session-11-gaps-that-need-no-server-and-no-change-of-format): D287 to D298
- [Session 11, milestone B: losing a key](#session-11-milestone-b-losing-a-key): D299 to D301
- [Session 11, milestone C: losing the disk](#session-11-milestone-c-losing-the-disk): D302 to D304
- [Session 11, milestone D: knowing it works](#session-11-milestone-d-knowing-it-works): D305 to D308
- [Session 12, milestone 0: measuring with a network](#session-12-milestone-0-measuring-with-a-network): D309
- [Session 12, milestone A: compression](#session-12-milestone-a-compression): D310 to D313
- [Session 12, milestone B: cutting](#session-12-milestone-b-cutting): D314
- [Session 12, milestone C: packs](#session-12-milestone-c-packs): D315 to D318
- [Session 12, milestone D: the write path](#session-12-milestone-d-the-write-path): D319 to D353
- [Session 13](#session-13): D354 to D361
- [Session 14](#session-14): D362 to D371
- [Session 15](#session-15): D372 to D388
- [Session 16](#session-16): D389 to D401
- [Session 17](#session-17): D402 to D414
- [kunai.io](#kunaiio): D422, D423, D424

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
- **Replaced in part by D173, D283 and D374.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** "deterministic DAG-CBOR" but does not say whether an empty
  optional field (`prev`, `meta`, `enc`, `author`, `generation`, `keys`) is
  left out or encoded as null.
- **Done:** every field is always present; empty optional fields are `null`.
  The only field ever absent is `sig`, and only in the bytes that are signed.

### D7. Strict, canonical decoding
- **Replaced in part by D374.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** silent.
- **Done:** a record is accepted only if it re-encodes to exactly the same
  bytes. This rejects non-canonical encodings and unknown fields, so a CID
  always names one meaning. Kubo's `dag/get` → `dag/put` round trip returns
  the same CID for kunai's records, which confirms the encoding is canonical.

### D8. Domain-separated signatures
- **Replaced in part by D143.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** "a record is signed over its deterministic DAG-CBOR encoding with
  the `sig` field absent."
- **Done:** the signed message is a domain string followed by that encoding:
  `kunai/v1/version-record\0`, `kunai/v1/head-record\0`, `kunai/v1/command\0`.
- **Why:** one pin key signs version records, head records, unpin commands
  and IPNS records. The prefix makes it impossible for a signature on one
  kind to verify as another. IPNS already does this (`ipns-signature:`).

### D9. Purpose tags in associated data, and metadata's associated data
- **Replaced in part by D146 and D152.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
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
- **Replaced by D152.**
- **Spec:** head `keys` is a "map from epoch to that epoch's content key".
- **Problem:** DAG-CBOR map keys must be strings.
- **Done:** `keys` is a list of `{epoch, key}`, required to list epochs
  0, 1, … in order.

### D11. Epoch equals generation
- **Replaced by D152.**
- **Spec:** an epoch "increases each time links are revoked"; the link key
  has a generation that starts at 0. Their relationship is not stated.
- **Done:** they move together: generation g's head starts epoch g. New
  versions use epoch = current generation. A revoke wraps epochs 0..=g under
  link key g.

### D12. Metadata fields
- **Replaced in part by D72.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** `meta` = "title, media type, language hint".
- **Done:** `{title: text|null, mime: "text/markdown"|"text/plain", lang: text|null}`.

### D13. Text only
- **Replaced in part by D74, D219 and D267.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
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
- **Replaced in part by D70.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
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
- **Replaced in part by D257.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** SQLite through `sqlx` (a suggestion).
- **Done:** `rusqlite` 0.44 with the bundled SQLite, behind a mutex. One box,
  short queries, no async driver needed, and no build-time database for
  `sqlx`'s checked queries. `u64` columns need rusqlite's `fallible_uint` feature.

### D19. The server enforces the current epoch for new private versions
- **Replaced by D152.**
- **Spec:** every version is encrypted with "the content key of the epoch it
  was published in".
- **Done:** a private version is accepted only if its `enc.epoch` equals the
  head's current generation. Otherwise a client could keep publishing under a
  pre-revocation key, and "versions published after it are out of reach"
  would not hold.

### D20. Cache rules, and why negotiated URLs are not shared-cacheable
- **Replaced in part by D152 and D200.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** permanent links and public blocks immutable; latest links short
  and purged on publish; keyed requests `no-store`; page or raw chosen by
  `Accept` on the same URL.
- **Problem:** Cloudflare ignores `Vary: Accept` on standard plans, so caching
  a negotiated URL lets a browser receive raw text or `curl` receive HTML.
- **Done:**
  - any request carrying `?k=`: `no-store`, always (pages, raw and alias redirects);
  - negotiated URLs (`/p/…`, `/p/…/v/n`, `/v/…`): `private, no-cache`, `Vary: Accept`
    (was `private, max-age=60` until milestone 5; see D40);
  - `/raw` of a fixed version (`/v/<cid>/raw`, `/p/<id>/v/<n>/raw`) and
    `/api/v1/blocks/<cid>`: `public, max-age=31536000, immutable`;
  - `/p/<id>/raw`: `public, max-age=30`;
  - `/api/v1/pins/<id>` and `/api/v1/ipns/<id>`: `public, max-age=5`;
  - errors: `no-store`.
  Cloudflare purge (latest URLs on publish; removed URLs on unpin and deny):
  set `KUNAI_CF_ZONE` and `KUNAI_CF_TOKEN`. The purge lists are tested against
  a fake Cloudflare API (D57); the real API is untested (no account).

### D21. Superseded head records are always unpinned
- **Replaced in part by D119.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Since D119 a publish leaves the deletion to the background loop.
- **Spec:** on revoke, "the server pins [the new head] and unpins the old head record".
- **Done:** every new head (publish or revoke) unpins and deletes the
  previous one. Only the current head record is hosted, so the wrapped keys of
  earlier generations are not handed out by kunai after a revoke.

### D22. What unpin removes
- **Replaced in part by D59, D152 and D157.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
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
- **Replaced in part by D187.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** the keychain stores "the next pin index"; nothing prevents two
  devices from deriving the same index.
- **Done:** a client takes the next local index, checks
  `GET /api/v1/pins/<id>` (404 means free) and publishes. The server refuses
  version 1 for a pin that already exists (409), and the client moves to the
  next index. Two devices racing therefore cannot both own one pin; at worst
  an index is skipped. The CLI keeps its counter in `~/.config/kunai/state.json`
  and finds the index of a pin it owns by deriving up to 4096 past it.

### D24. Status codes
- **Replaced in part by D122 and D157.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- 201 new pin; 200 new version, idempotent repeat, or revoke.
- 409 conflict: stale `prev`, non-increasing `seq`, or version 1 of an
  existing pin. The body's `current` names the head to rebase on.
- 403 private content without a key, or with a key that does not open it.
- 410 removed by its author. 451 denylisted. 429 rate limited.
- 503 if a block cannot be pinned in Kubo (nothing is indexed).

### D25. IPNS put failures do not fail a publish
- **Replaced in part by D122.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** the server publishes the IPNS record on publish.
- **Done:** blocks must be pinned or the publish fails. A failed `routing/put`
  (for example, an empty DHT routing table right after start) is logged and
  left to the 12-hour republisher; kunai serves latest links from its index anyway.
  Since milestone 7 the put also runs after the response (D53).

### D26. Denylist mechanics
- **Replaced in part by D204.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** the operator can block a CID or a pin from being served or re-published.
- **Done:** `kunai-server deny <pin|cid> [--reason]`, `allow`, `denylist`.
  Denying also unpins from Kubo (so the IPFS network stops fetching it from
  this node) and skips the pin in the republisher. `KUNAI_DENY_PURGE=1` also
  deletes the blocks from the block store. Denied content returns 451.

### D27. Recovery commands
- **Replaced in part by D207.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** a recovery table (index from blocks, bucket from Kubo, Kubo from
  the bucket).
- **Done:** `kunai-server reindex`, `restore-store`, `resync-kubo`. The latest
  signed IPNS record of each pin is also written to the block store as
  `ipns/<pin id>`, which is what `reindex` starts from. All three are covered by
  `scripts/m3-e2e.sh`.

### D28. Short aliases
- **Replaced by D152.**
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
- **Replaced in part by D175 and D300.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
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
- **Replaced in part by D174, D175 and D186.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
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
- **Replaced in part by D296.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** the seed stays in the browser.
- **Done:** IndexedDB (`kunai` database), with `navigator.storage.persist()`
  requested. Safari can still evict it after seven days without a visit,
  which is why the UI asks for a passkey or a seed export before the second
  pin. (That prompt is milestone 5 work; at the end of milestone 4 the passkey
  is offered only on `/me`.) The seed export is the CLI's text format (D49):
  the downloaded file can be used as the CLI's key file
  (`~/.config/kunai/seed`) or as `KUNAI_SEED`. The CLI has no import command.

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
- **Done:** `scripts/verify.sh 1|…|7|all` runs every check for a milestone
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

## Milestone 5: web client

### D38. Rendering (kunai-render)
- **Replaced in part by D130.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** Markdown through pulldown-cmark, sanitized with ammonia, code
  highlighted with syntect; public pins render on the server, browser-only
  private links in WASM with the same crate.
- **Done:** `crates/kunai-render`, used by the server and (without
  highlighting) by the browser. Choices the spec does not make:
  - Images, both Markdown images and raw `<img>`, become links. Loading an
    image from a third-party host would tell that host who reads the pin.
    (The first version only converted Markdown images; its tests caught raw
    `<img>` getting through.)
  - Highlighting emits `hl-` prefixed classes and ammonia keeps only `hl-`
    classes, so a pin cannot use the page's own classes. The style sheet is
    generated from syntect's InspiredGitHub theme and served as `hl.css`.
  - Code over 256 KiB is shown without highlighting, to bound render time.
  - syntect uses its pure-Rust regex engine (`regex-fancy`), so the crate also
    builds for wasm32.

### D39. Two WASM modules; the browser renders without highlighting
- **Replaced in part by D130.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** "If syntect makes the WASM bundle too large: highlight on the
  server only and render browser-only private pins without highlighting."
- **Done:** the browser build has no highlighting. Even without it, ammonia's
  HTML parser doubled the module (344 KB to 779 KB gzipped). So rendering is
  its own module, `kunai_render_wasm` (404 KB gzipped), loaded only by pages
  that decrypt in the browser (`#k=` links, and owners reading their own
  private pins). Every other page loads `kunai_wasm` alone: 273 KB gzipped,
  built with a size profile (`[profile.wasm]`: `opt-level = "z"`, full LTO).

### D40. Pin pages are revalidated, not cached for 60 s
- **Replaced by D152 and D161.**
- **Was (D20):** negotiated URLs `private, max-age=60`.
- **Problem (found by the milestone 5 browser test):** after publishing
  version 2, the author's browser showed version 1 at the latest link for up
  to a minute. A purge reaches a CDN, not a browser's private cache, and even
  fixed-version pages show "version n of latest" and the newer-version note.
- **Done:** `private, no-cache` for every negotiated response, page or raw.
  `/raw` URLs keep their rules (immutable for fixed versions, 30 s for the
  latest). The pin page also checks the latest version in the browser and
  adds the newer-version note itself if the page it got is stale.

### D41. The editor: CodeMirror core, in a shadow root
- **Replaced in part by D130.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** CodeMirror 6 for the editor.
- **Done:**
  - No language modes in the editor. The Markdown mode alone pulls in the
    HTML, CSS and JavaScript parsers and nearly doubles the bundle (94 KB to
    180 KB gzipped); code is highlighted where it is read, on the pin page.
  - The editor is mounted in a shadow root. CodeMirror injects styles at run
    time: in a document with a `<style>` element, which the content security
    policy (`style-src 'self'`) blocks; in a shadow root with constructable
    style sheets, which it allows. The alternative was a per-response style
    nonce, a weaker policy for no gain.
  - The language guess runs on paste and on typing, until the user picks a
    language.
  - Built from `web/` with pinned versions and a lockfile; the CodeMirror
    licenses (MIT) are shipped next to the bundle as
    `editor.js.licenses.txt`, generated from the packages esbuild actually
    bundled. This is a notice for third-party code; kunai itself has no
    license, as instructed.

### D42. Static assets live under one build directory
- **Problem (M4 code):** `app.js?v=<hash>` imported `./kunai.js` with no
  version, cached for five minutes, so after a deploy a browser could run a
  new `app.js` against an old `kunai.js` and WASM.
- **Done:** every asset is served at `/static/<build>/<name>`, where `<build>`
  is a hash over all assets. Relative imports stay inside one build, and all
  of it is immutable. A page from an older build gets the current files,
  uncached. `/static/<name>` serves the current build uncached, for tools.

### D43. What the verified panel proves
- **Replaced in part by D67.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** verification runs in the browser against the raw blocks, so it
  does not rely on the server's word.
- **Done:** the browser fetches the IPNS record, head record, every version
  record back to version 1, and the content block; it checks every signature,
  link and hash in WASM, and requires the version the page describes (CID,
  content CID, number) to be the one that verifies. A tampered block or a
  misdescribed page shows "Verification failed" (both tested).
- **Limit, stated in the panel:** public pins and `?k=` pins are rendered by
  the server. The browser proves the bytes, not the server's HTML of them.
  "Show the verified text" displays the exact bytes the browser checked.
  Pins decrypted in the browser (`#k=`, owners) are rendered from the
  verified bytes.

### D44. Ownership states and the passkey prompt
- **Replaced in part by D344.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** "This device only" by default without nagging; the passkey prompt
  is offered on the second pin or the first new version.
- **Done:** the prompt appears in the sealed state on the second pin or the
  first new version while the key is on this device only, and only once,
  whether or not it is dismissed. `/me` always has the button. Viewing pins
  never creates a key (tested): a key is made on the first publish.

### D45. Owner actions on the pin page
- **Replaced in part by D342.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** owner actions on the pin page; "New version", never "Edit".
- **Done:** shown when the key on this device derives the pin: "New version"
  (opens `/#new-version=<pin>`, which reloads the editor even when followed
  from the editor itself), "Remove this version", "Remove pin". After
  removing the shown version the page goes to the latest one rather than
  reloading a URL that now answers 410. Key rotation: D48.

### D46. Language guess: code fences mean Markdown
- **Problem (found by the milestone 5 browser test):** a Markdown note with a
  fenced Rust block was guessed as Rust, because the guesser read the fenced
  lines. **Done:** a fence at the start of a line means Markdown (core unit
  test added).

### D47. Secret scanning: which patterns, what happens on a finding
- **Replaced in part by D134, D152 and D169.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** "patterns for common credentials (cloud keys, tokens, private key
  headers)" and "warns", before a public publish, in `kunai-core`.
- **Patterns:** AWS key ID and secret key, Azure storage key, GitHub, GitLab,
  Slack (token and webhook), Google API key, Stripe live keys, Anthropic,
  OpenAI (including `proj-`, `svcacct-`, `admin-`), Hugging Face, npm, PyPI,
  SendGrid, DigitalOcean, Shopify, private keys, JWTs, passwords in URLs,
  kunai's own seed, and a kunai link carrying its `k=` key (not a credential,
  but quoting one in a public pin publishes that private pin). One finding per
  line and kind; an Anthropic key is not also reported as an OpenAI key.
- **Departure: a private key header alone is not a finding.** The header must
  be followed by key material (on the same line after an escaped `\n`, or on
  the next line that is not blank or an armor header). Real code names the
  header in docs and parsers far more often than it contains a key; a pasted
  key always has its body. Also not findings: AWS key IDs ending in `EXAMPLE`
  (AWS's documented placeholders) and URL passwords that are placeholders
  (`pass`, `password`, `secret`, `xxx`, `${VAR}`, `{...}`, `<...>`).
- **Measured:** `scripts/scan-corpus.sh` scans every crate source in the
  local cargo registry and `web/node_modules` (15,686 files, 236 MB here).
  Before the three rules above, 32 files were flagged; after, 10 (0.064%),
  all URL-parser and proxy tests with literal `user:password@host` URLs,
  which are credential-shaped by design. The gate fails above 0.5%. The
  corpus is whatever the registry holds, so the counts vary by machine.
- **On a finding:** the browser lists line numbers and kinds (never the
  matched text) and asks to confirm; dismissing publishes nothing. For a new
  version the scan runs at "Review changes" and is not asked again when the
  reviewed text is published. The CLI prints the same list and refuses unless
  `--allow-secrets` is given: a command run by an agent cannot answer a
  prompt, and a warning on stderr alone would be published past. Private pins
  are not scanned (spec: never in v1).
- The same `kunai-core` code runs in both; the wasm32 vector test checks the
  same findings on the same text.

### D48. Replacing a share link in the browser
- **Replaced by D152.**
- **Spec:** rotation; "the UI says this plainly" (the limit).
- **Done:** on a private pin's page, the owner sees "Share links" (share,
  browser-only `#k=`, this version's permanent link, this version by number),
  derived on the device from the current head record, and "Replace share
  link". The confirmation says every shared link stops working on every
  instance, that whoever opened the old link may have kept the text, that
  whoever also saved the old head record can still decrypt the versions from
  before now, and that versions published afterwards are out of reach. After
  it, the new links are shown in place of the old ones. The page's own URL is
  left as it was.
- **A page opened with an old `?k=`** gets the server's plain-text 403 ("This
  link's key does not open this pin. It may have been revoked.", `no-store`);
  one opened with an old `#k=` shows the same sentence in place of the
  content, since only the browser knows the key.

### D49. Seed text format
- **Spec:** the seed can be exported as a file; no format given.
- **Was:** bare base64url (43 characters), which nothing could recognize as a
  key. **Now:** `kunai-seed-v1:<base64url>` in key files, `kunai key export`,
  the browser export, and `KUNAI_SEED`. The prefix lets the secret scanner
  (and other people's scanners) catch a seed pasted into a public pin, and
  says which format a file is. Reading accepts the bare form too, so key
  files written before the change keep working (CLI and browser import both
  tested).

### D50. `#k=` on every link form
- **Replaced by D152.**
- **Checked (milestone 6 browser test):** `#k=` opens the latest link, a
  numbered old version, the permanent `/v/<cid>` link and a short alias (the
  fragment survives the alias redirect), decrypting and rendering in the
  browser, and none of the reader's requests carries the key. This settles
  the claim D28 made without a test. Links on the page (raw, permalink,
  versions) keep the key in the fragment.

### D51. Milestone 7 hardening review
- **Replaced in part by D122, D152 and D207.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **How:** an independent review of `kunai-server` against the spec's
  hardening list and the four non-negotiable rules, followed by checking
  each finding in the code before changing anything. It found 12 real
  problems, none of which broke the four rules in normal use. Each fix has a
  test in `crates/kunai-server/tests/e2e.rs`. Each test was shown to fail
  with its fix reverted.
- **Fixed:**
  1. Writes took a rate-limit token only after decoding and signature
     checks, so invalid requests were free. The per-address token is now
     taken first; the per-pin token is taken once the pin is known.
  2. IPv6 clients now get one bucket per /64 (D52).
  3. The write lock was held across Kubo's DHT put (D53).
  4. Denying a version CID left its content block served.
  5. Revoke ignored the denylist.
  6. Several cached URLs were missing from Cloudflare purges, and `deny`
     could exit before its purge was sent (D57).
  7. A `k=` key on a route that does not read keys (blocks, pin info,
     assets) left the response cacheable. Now any request with a `k`
     parameter is `no-store`, whatever the route.
  8. Aliases could be created for a denied pin, and alias creation had no
     per-pin limit.
  9. There were no timeouts or connection cap (D54).
  10. The republisher re-announced pins whose head or latest version was
      denied. Pin info and IPNS records of such pins were served, and pin
      info showed a denied version's title.
  11. `restore-store` let Kubo fetch from the network, and stopped at the
      first missing block. Now it reads Kubo's local copy only
      (`offline=true`), skips denied blocks, and reports gaps.
  12. Kubo error text, which names Kubo's internal URL, was returned to
      clients. Now it is logged and the client gets a fixed message.
- **Checked and unchanged:** key parsing in every position; `no-store` on
  every error and redirect; logs and the database holding no keys; HTML
  escaping; parameterized SQL; no path traversal (pin IDs and CIDs are
  parsed before use); body limits; no SSRF (Kubo and Cloudflare URLs come
  from config only).

### D52. Client address for rate limits
- **Replaced in part by D238.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** token buckets per IP address.
- **Done:** an IPv6 address counts per /64, since one host usually holds a
  whole /64. IPv4-mapped addresses count as IPv4. Behind a reverse proxy,
  every client would share the proxy's address and one bucket, so
  `KUNAI_CLIENT_IP_HEADER` (for example `X-Real-IP`) names a header that the
  proxy overwrites. `KUNAI_TRUST_CLOUDFLARE` is the same option for
  `CF-Connecting-IP`. Both are off by default: anyone who can reach kunai
  directly could set the header. A value that does not parse as an IP
  address falls back to the connection's address.
- **Not done:** there is no global cap on new aliases or keychains. Each is
  limited per address and, for aliases, per pin. A cap on the whole
  instance would let one client lock everyone else out of creating them.

### D53. IPNS puts run after the response
- **Replaced by D122.**
- **Spec:** publish step 5 pins the blocks and publishes the IPNS record,
  then step 6 updates the index.
- **Problem:** the global write lock, which keeps head checks and index
  updates in order, was held across Kubo's `routing/put`. On the real DHT
  that put can take tens of seconds, which would queue every write on the
  instance behind it.
- **Done:** blocks are still pinned in Kubo under the lock, so a publish
  fails if pinning fails. The signed IPNS record is written to the block
  store under the lock. The DHT put is spawned and is not awaited. D25
  already made a failed put non-fatal; the republisher re-puts every 12
  hours. If two puts race, Kubo keeps the record with the higher sequence.
  Verified only against offline Kubo.

### D54. Timeouts and a connection cap
- **Spec:** silent.
- **Problem:** `axum::serve` gives hyper no timer, so no header-read timeout
  applies. A client sending headers one byte at a time, or a body that never
  ends, holds its connection open indefinitely.
- **Done:** `kunai_server::serve` is a small accept loop on hyper-util with:
  - a 15 s header-read timeout;
  - a 60 s timeout for the whole request (408);
  - a cap of 1024 open connections (more are closed on accept).
  All three are configurable. Tests cover a slowloris client, a body that
  stops arriving, and a third connection over a cap of two.

### D55. Denylist details
- **Replaced in part by D59 and D152.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Denying a version CID also denies its content block, because the text is
  in the content block. The operator sees the version CID in a `/v/<cid>`
  link. (Since D59: only for public versions.)
- Pin info keeps a denied version in the list, since the chain is public
  and signed. Its title is removed and `"denied": true` is added.
- The denylist is checked by publish, revoke, alias creation, every read
  route, the republisher, `resync-kubo` and `restore-store`.

### D56. Self-hosting with Docker Compose
- **Spec:** Kubo with the `server` profile, swarm port 4001 open on TCP and
  UDP, RPC and gateway bound to localhost.
- **Done:** `deploy/compose.yaml`, with `ipfs/kubo:v0.41.0` (D30) and
  kunai's image.
  - kunai runs in Kubo's network namespace (`network_mode: service:kubo`),
    so the RPC and gateway really are bound to 127.0.0.1 and kunai still
    reaches them. The test confirms that neither answers on the container's
    own address.
  - Kubo's gateway moves to 8081, because 8080 in that namespace is kunai's.
  - `deploy/kubo-init/001-kunai.sh` runs on every Kubo start. It sets those
    addresses, `Provide.Strategy pinned` and `Gateway.NoFetch`. The
    gateway's NoFetch matches "only what kunai pinned is served".
  - Published ports: kunai's 8080, on 127.0.0.1 by default, for a TLS proxy
    in front; and 4001 on TCP and UDP.
  - The image builds both binaries in `rust:1.97-slim-bookworm` and runs
    them on `debian:bookworm-slim` as uid 10001. The image has no apt
    packages: CA roots come from the build stage, and the health check is
    `kunai-server healthcheck`. Debian's mirror is unreachable from this
    sandbox, and the image is smaller this way too.
  - `scripts/docker-build.sh` takes an optional proxy CA as a build secret.
    That is how it was built here. The plain build path, with no proxy, has
    not been run.
- **Tested** (`scripts/m7-compose.sh`), with Kubo started `--offline` by a
  test override:
  - publish and read through the stack, and content pinned in its Kubo;
  - the exposure checks above;
  - the non-root user;
  - restart;
  - backup, deleting the volume, then restore;
  - no key in the logs.
  Kubo announcing to the real network is untested here.

### D57. Cloudflare purges
- **Replaced in part by D152, D200 and D230.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Done:** a pin's latest URLs are purged on publish and on revoke:
  `/p/<id>/raw`, `/api/v1/pins/<id>` and `/api/v1/ipns/<id>`. The superseded
  head block is purged too, so the CDN stops serving the old wrapped keys
  (D21).
- **One version's URLs:** `/v/<cid>/raw`, `/p/<id>/v/<n>/raw`, and its
  version and content blocks. These are purged when that version is
  unpinned, and for every version on a whole-pin unpin or a deny.
- **`deny`:** it now waits for Cloudflare's answers before exiting, and
  reports any failures.
- **Tests:** a hidden `KUNAI_CF_API` points the server at a fake API that
  records the requests. The tests check each list, the zone and the bearer
  token. The real Cloudflare API is untested.

### D58. Backups
- **Replaced in part by D155 and D253.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Spec:** "backups" is in milestone 7, with no detail.
- **Done:** `kunai-server backup <dir>` and `kunai-server restore <dir>`.
  - **What backup writes:** a `VACUUM INTO` snapshot of the index
    (consistent while the server runs); then every block the snapshot
    names, checked against its CID; then each pin's latest IPNS record. The
    index is the only copy of aliases, keychains and the denylist.
  - **Incremental:** blocks are immutable, so a block already in the backup
    is not copied again.
  - **What restore checks:** every block against its CID and every IPNS
    record's signature before writing it. It refuses to replace an existing
    index without `--force`, and is followed by `resync-kubo`.
  - **Where it is tested:** in `e2e.rs` (incremental runs, a tampered block,
    `--force`, aliases and the denylist surviving, publishing after the
    restore) and in the Compose test (a lost data volume). Procedure:
    `docs/self-hosting.md`.

## Review fixes (after milestone 7)

### D59. Block references: a block is shared, not owned
- **Replaced in part by D73 and D78.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Defect:** the index had one `blocks` row per CID (`INSERT OR REPLACE`),
  so a block used by two pins, or by two versions of one pin, had one owner.
  Unpinning dropped the content CID unconditionally. Anyone could delete
  another pin's content: publish the same public text, or a private pin
  whose version record names a copy of someone else's ciphertext (the
  server cannot tell a copy from an original), then unpin.
- **Done:** schema version 1 (`PRAGMA user_version`) replaces `blocks`
  with `refs(cid, mh, pin, n, kind)`: one row per block per version that
  uses it (`content`, `version`, with the version number) and one for each
  pin's current head (`head`, n = 0). The primary key is all of
  (cid, pin, n, kind), so A/B/A in one pin holds two content references.
  - **Deleting:** unpin, revoke and publish (superseded head) remove
    references, then `api::release` deletes from the store and from Kubo
    only the CIDs that no reference names.
  - **Denying:** a block is denied if its CID is on the denylist, or if
    every reference to it is denied (its pin is, or, for content and
    version blocks, that version's record is). `/api/v1/blocks/<cid>` uses
    exactly this (`Db::block_servable`). `deny` evicts only the blocks that
    are now denied, with or without `KUNAI_DENY_PURGE`; the summary says how
    many were kept because another pin uses them.
  - **D55 narrowed:** denying a *private* version no longer adds its content
    CID to the denylist. Otherwise an operator who denies an abusive copy
    would take down the original ciphertext's owner. Denying a *public*
    version still denies its text by CID, so the same text in another pin
    is denied too; that is the point of denying text.
  - **`KUNAI_DENY_PURGE`** is now a `Config` option (same variable).
  - **reindex, backup, restore, resync-kubo, restore-store** all work from
    the references (distinct live CIDs).
- **Migration:** on open, a schema 0 index is upgraded in one transaction:
  `refs` is built from the pins and versions tables (head of each live pin;
  version record of each version of a live pin; content of each version not
  removed), then `blocks` is dropped. A newer schema than the binary knows
  is refused. Tested against `tests/fixtures/index-v0`, an index written by
  the milestone 7 server (`e943c11`) through its own CLI, regenerated with
  `scripts/make-index-fixture.sh`. The migration cannot bring back blocks
  that schema 0 already deleted through this defect; reindex shows those
  versions as removed.

### D60. Tombstones for unpinned versions
- **Problem the review did not name:** `reindex` marked a version removed
  when its content block was missing. With shared blocks, an unpinned
  version's content can still be present (version 3 repeats version 1), so
  a rebuilt index would bring version 1 back.
- **Done:** unpinning a version writes an empty object `removed/<pin>/<n>`
  to the block store. reindex reads them; backup copies them to
  `store/removed/<pin>/<n>`; restore puts them back. This adds to the block
  store layout only. No record, link or encoding changes.

### D61. Kubo pins are direct, and Kubo's blocks are keyed by multihash
- **Replaced in part by D78 and D207.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Problem the review did not name:** blocks were put with `pin=true`, a
  recursive pin. A head record links to its version, which links to its
  content and its predecessor, so a pin's head kept its whole history in
  Kubo. Unpinning one version removed it from kunai but Kubo kept serving
  the content to the network: `block/rm` failed with "pinned via <head>",
  and the error was discarded. Checked against Kubo 0.41: after unpinning
  version 1, `block/get` of its content still succeeded.
- **Done:**
  - Blocks are pinned directly (`block/put`, then `pin/add
    recursive=false`); kunai's references decide each block's life.
  - `block/rm` errors are now reported (logged as warnings).
  - Kubo stores blocks by multihash. A raw block and a dag-cbor block with
    the same bytes are one block there (checked: `block/rm` of the raw CID
    deleted a pinned dag-cbor block). A copier can publish someone's head
    record bytes as private "content". So `refs.mh` records each block's
    multihash, and a block is removed from Kubo only if no other live CID
    has the same multihash.
  - **Upgrading a Kubo node:** run `kunai-server resync-kubo` once after
    upgrading. It pins every served block directly, turns kunai's old
    recursive pins into direct ones, and removes content of unpinned
    versions that only an old recursive pin was keeping. Until then, unpins
    work for new pins; old pins keep their history in Kubo as before.

### D62. One cacheable spelling per URL
- **Replaced in part by D200.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Defect:** responses carried a public cache header for any spelling of
  a URL, but purges name only the canonical one. `/v/<cid>/raw?x=1`, an
  upper-case CID (`BAFY…`, base32upper), a base36 CID (`k2…`), an
  upper-case pin ID, `/v/01/raw` and percent-encoded paths were all public.
  Each was a cache entry that no purge would reach: a version unpinned or
  denied stayed served from the CDN under those spellings.
- **Choice: refuse or no-store, not redirect.** The task allowed either.
  A redirect would have to keep the query string (`?k=` is the share-link
  key on raw links and must reach the handler), so it would only fix the
  ID spellings; one rule for everything is simpler to check.
  - **IDs:** every cacheable route parses strictly (`api::canonical_pin`,
    `canonical_cid`, `canonical_number`): the ID must equal its canonical
    form, else 400 naming the canonical form. Pin pages and HTML views use
    the same parsers. Write routes (publish, unpin, alias creation) are
    not cached and keep the lenient parser.
  - **Everything else:** the response middleware replaces any `public`
    Cache-Control with `no-store` when the request has a query string or a
    `%` in its path. It runs after every handler, so it also covers assets,
    aliases and routes added later.
- **Not changed:** encoding rules and link formats. Links kunai makes were
  already canonical; a hand-typed upper-case link now gets a 400 that names
  the canonical form.
- **Tested:** `only_canonical_urls_are_publicly_cacheable` requests every
  cacheable route canonically (must be public) and with query strings,
  upper-case IDs, other multibases, padded numbers and percent-encoding
  (must not be). Cloudflare settings are in `docs/self-hosting.md`, marked
  unverified.

### D63. Republishing at scale
- **Replaced in part by D122.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Defect:** `republish_all` put one record at a time. On the real DHT a
  put can take tens of seconds and records expire after 48 hours, so one
  worker covered a few thousand pins, and one hung put stalled the cycle
  for the HTTP client's 120 s.
- **Done:**
  - **Concurrency:** puts run through a bounded stream
    (`buffer_unordered`), `KUNAI_REPUBLISH_CONCURRENCY` at a time (default
    32), each under `tokio::time::timeout`
    (`KUNAI_REPUBLISH_PUT_TIMEOUT_SECS`, default 120). Failures and
    timeouts are logged and counted, never retried within the cycle.
  - **Stalest first:** schema 2 adds `pins.ipns_put`, the time of the last
    successful put of the pin's *current* record. Publish and revoke reset
    it to NULL. A success is recorded only if the record put is still the
    pin's record, so a late success for a superseded record does not mark
    the new one as published. Cycles order by never-put first, then oldest
    put.
  - **Publish path:** the first put of a new record now starts after the
    index commit (it used to start before), with the same timeout, and
    records its success too.
  - **Cycle time:** each cycle's duration and counts go into a new `meta`
    table. A warning is logged when a cycle exceeds
    `KUNAI_REPUBLISH_WARN_SECS` (default 24 h, half the 48 h expiry).
    `/healthz` reports the last cycle and `oldest_unpublished_secs`: the
    age of the stalest record (since its last successful put, or since it
    was received if never put). It is reported only; `ok` is unchanged.
  - **Pause:** `KUNAI_REPUBLISH_SECS` is now the pause between cycles, not
    a period.
- **Migration:** schema 1 → 2 adds the column, an index on
  `(removed, ipns_put)` and `meta`. Migrated pins start with NULL, so the
  first cycle after an upgrade puts everything (as every cycle did before).
  Tested against `tests/fixtures/index-v1`, written by `5d13e9f`.
- **Tested** with a fake Kubo RPC that delays, hangs or fails per pin:
  the bound is reached and never exceeded, a hung put costs one slot for
  the timeout only, failed puts are not recorded and go first next cycle,
  ordering is exact at concurrency 1, and `/healthz` shows the numbers.
  The real DHT put times are not measured (`scripts/ipns-measure.sh` is for a public server).
- **Not changed:** IPNS record validity (left open by the review).

### D64. Byte budgets and a disk high-water mark
- **Replaced in part by D288.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Review item:** write counts alone let one address fill the disk with
  1 MiB versions (30 a minute is 1.8 GB an hour).
- **Done:**
  - Two more token buckets, counted in bytes of the request body: per
    client address (16 MiB burst, 4 MiB a minute) and per pin key (8 MiB,
    2 MiB a minute). The address bucket is taken before parsing, like the
    write count; the pin bucket once the signature names the pin. A refusal
    is 429 with `"error": "byte_budget"`. They apply to publish and revoke,
    the routes that carry records; unpin and alias bodies are tiny and
    already counted. A burst below the 1 MiB content cap would refuse every
    large version; the defaults are well above it.
  - A disk high-water mark (`KUNAI_DISK_HIGH_WATER_PCT`, 90): `statvfs` on
    the data directory, counting root-reserved space as used. Past it, a new
    pin is refused with 507 `instance_full` and a message that says
    existing pins still work. Updates stay accepted, since refusing them
    would freeze every pin and the per-pin byte budget already bounds them.
    `/healthz` reports `disk.used_pct` and `accepting_new_pins`.
  - **Not covered:** with `KUNAI_BLOCKSTORE=s3`, the mark measures the
    local disk (the index and Kubo), not the bucket. Kubo's own datastore
    is on the `kubo` volume; when that is a different disk, it is not
    measured.
  - **Budgets are per process** and reset on restart, like the write
    counts.

### D65. A write lock per pin and per block, and Kubo timeouts on the write path
- **Replaced in part by D122.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Review item:** one global write lock serialized every publish, revoke
  and unpin on the instance, and it was held across Kubo calls with a 120 s
  client timeout. One slow `block/put` stopped every author.
- **Done:**
  - `locks::KeyedLocks`: async mutexes by key, removed from the map when
    nobody holds or waits for them.
    - `pin:<id>` is held by publish, revoke and unpin for the whole
      check-then-write, as the global lock was.
    - `cid:<cid>` is held by publish and revoke from putting a block until
      the reference is committed, and by `release` while it checks
      references and deletes. Without it, per-pin locking would reopen
      the D59 race between two pins sharing a block: one pin's unpin
      could see no references and delete the block just after another
      pin stored it, before that pin committed its reference.
    - Lock order: a pin lock, then block locks in sorted order, and block
      locks are dropped before `release` takes them one at a time, so no
      cycle is possible.
    - The keychain uses `keychain:<credential>`.
  - `KUNAI_KUBO_WRITE_TIMEOUT_SECS` (15): every Kubo call on the write path
    is bounded. A timed-out `block/put` makes the publish fail with 503
    `ipfs` (retryable, nothing indexed).
  - An unpin whose Kubo call fails or times out is queued in a new
    `kubo_unpins` table. Every republish cycle and `resync-kubo` retry the
    queue, skipping a block that is served again by then. The unpin itself
    succeeds, and the block is already gone from kunai's store.
    `kubo_unpins` is created on open like the other tables, with no schema
    version change: the table is additive and older binaries ignore it.
- **Not locked:** operator commands run in another process (`deny`,
  `reindex`, ...) and do not share these locks, as before. Run `reindex`
  and `restore` with the server stopped.
- **Tested:** with a fake Kubo whose `block/put` hangs for one pin, another
  pin's publish completes in well under a second and the stuck one gets
  503 within the timeout. With the global lock it waited behind the hang
  (checked: the test failed before the change). A hung `pin/rm` is queued
  and done by the next republish cycle.

### D66. Rollback detection in the browser and the CLI
- **Review item:** an instance (or a cache, or a gateway) can serve an
  older head: correctly signed, just not the newest. Nothing noticed.
- **Done:**
  - **CLI:** `SeenSeqs` keeps the highest verified IPNS sequence per pin in
    `seen.json` in the config directory. `Checked` wraps any source (an
    instance or a gateway) and checks each IPNS record before anything else
    is fetched. A lower sequence is an error that starts `rollback:` and
    names both sequences. `get`, `history`, `verify` (instance or
    `--gateway`) and the state read before `update` go through it.
    `verify` also prints that the latest version is the source's word.
  - **Browser:** `fetchState` does the same with `localStorage`
    (`kunai-seen-seq:<pin>`), so the pin page, the verified panel and the
    editor's update path all refuse a lower sequence. The verified panel
    now always says: "Freshness is the instance's word: signatures prove
    who wrote each version, not that no newer one exists."
  - Only a record whose signature verifies is remembered, so a forged
    high sequence cannot lock a pin out.
- **Limits:** this catches a rollback only on a machine or browser that
  has seen the newer state. A first visit, a private window, or cleared
  storage accepts whatever the instance serves. Withholding the newest
  version from a new reader cannot be detected without a second source:
  `kunai verify --gateway` against another gateway is that check.
- **Tested:** `the_cli_refuses_a_rolled_back_head` (a source serving the
  older IPNS record) and `tests/browser/fixes.cjs` (Playwright routes the
  IPNS request to the older record after the page verified the newer one).

### D67. Long histories: paging and verifying the shown version first
- **Replaced in part by D161.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Review item:** the pin page and `/api/v1/pins/<id>` listed every
  version (up to 10,000), and the verified panel walked the whole chain
  before showing anything.
- **Done:**
  - **API:** `/api/v1/pins/<id>` returns the newest 100 versions and a
    `page` object: `total`, `limit`, `before` and `next` (the URL of the
    next page, or null). `?before=<n>` continues below version n, and
    `?limit=` takes 1 to 1000. Both are parsed strictly (400 otherwise).
    Paged URLs carry a query string, so they are `no-store` (D62); the
    first page stays cacheable and is what publishes purge.
  - **Pin page:** 50 versions per page, with "Older versions"
    (`?before=<n>`) and "Newest versions" links. An old version's page
    lists the page around it, so it is marked as shown. Raw responses no
    longer load the version list at all.
  - **Verified panel:** checks the IPNS record, the head, and then the
    shown version's own record (signed by the pin's key) and its content.
    That is enough to show who wrote it and that the bytes are intact. The
    chain back to version 1 is walked when "Verify the full history" is
    pressed, which also checks the shown version is in that chain. The
    status reads "version n of latest". Before, it read "n of chain
    length", which was the same number.
  - **CLI:** `kunai history` and `verify` still walk the full chain; they
    are explicit requests for it.
- **Tested:** `pin_history_is_paged` (130 versions: pages, `next`, limits,
  bad parameters, the pin page's links). `tests/browser/fixes.cjs`: v2 of
  15 verifies after 4 block fetches, and the button walks all 15.


### D68. The revocation limit
- **Replaced by D152.**
- **Review item:** every head record of a private pin carries one wrapped
  key per share-link generation, so enough revocations push it past the
  64 KiB record cap. The builders produced such a head anyway, and the
  server answered "too large: record".
- **Spec:** silent on the number. The record cap (64 KiB) and the
  wrapped-key list are fixed by the record format, which this change keeps.
- **Done:** `kunai_core::build::MAX_GENERATION = 744`. A wrapped key is 88
  bytes in DAG-CBOR (for epochs 256 to 65535), and at generation 744 the
  head is 65,470 bytes with a small seq; a seq up to 2^64 adds at most 6
  bytes, so 744 fits for every seq. `prepare_revoke` refuses generation 745
  before building anything, and both builders check the encoded head
  against the cap as a backstop. The error says the share link cannot be
  revoked again, why, the limit, and to publish a new pin. The CLI and the
  web client (through WASM) use these builders. The server checks the head
  size before decoding and answers 413 `too_large` with the size, the cap
  and the limit. Documented in README, `kunai revoke --help` and
  docs/self-hosting.md.
- **Why a constant and not only the size check:** a client should say "the
  limit is 744" before trying, and the number is stable because the
  record format is.
- **Tested:** `revocations_stop_at_the_record_size_cap` (kunai-core: 744
  fits and verifies, a new version at 744 fits, 745 and 2000 are refused
  with the message). `an_oversized_head_record_is_refused_clearly`
  (server: forged, correctly signed heads at generation 800 posted to
  revoke and publish get 413 with the message; the pin is unchanged).

### D69. A removed latest version
- **Replaced by D156.**
- **Review item:** when the newest version was removed, `/p/<pin>`
  answered a bare 410, though older versions remained.
- **Spec:** says a removed version answers 410; silent on the latest link.
- **Done:** `/p/<pin>` (and `/p/<pin>/raw`), when the newest version was
  removed but an older one remains and the pin is not denied, still
  answers 410, with a body that says so:
  - for browsers, an HTML page: "Version n of this pin was removed by its
    author. It was the newest version." and a link to the newest version
    that remains (`/p/<pin>/v/m`). The link is `keep-key`, so a private
    pin's key (query or fragment) is carried over by the browser; the
    server never writes a key into the page.
  - for other clients, plain text naming the same URL (with `/raw` for
    raw requests).
  Both are `no-store`: the next publish or unpin changes the answer. The
  status stays 410 because the resource asked for (the latest version) is
  gone; the body is the pointer. A redirect was considered and not taken:
  it would silently show an older text as if it were the latest.
  "Newest that remains" is the newest version not removed by its author;
  if that one is denied, its own page answers 451. A removed version's own
  URL (`/p/<pin>/v/<n>`) and a fully unpinned pin keep the plain 410.
- **Tested:** `a_removed_latest_version_points_to_the_newest_remaining`
  (HTML and plain, the pointer moving from 2 to 1, `no-store`, the plain
  410 for a removed version's own URL and for a fully removed pin).
  `tests/browser/fixes.cjs`: a private pin opened with `#k=` shows the
  notice, the link keeps the key, and following it verifies and decrypts
  version 1.

### D70. The instance origin in the signed unpin command
- **Review item:** an unpin command was valid at any instance for five
  minutes, so anyone who saw it could replay it at another instance that
  holds the same pin.
- **Spec:** "the operation, the pin ID, the target, and a timestamp".
- **Done:** the command gains `origin`, the instance's origin in one
  canonical spelling (`kunai_core::util::origin`: lower-case `http` or
  `https` scheme and host, no default port, no path, no user info; IPv6 in
  brackets). `prepare_unpin(seed, index, instance_url, target, now)` takes
  any URL of the instance and signs its origin. The CLI passes its
  `--instance`; the web client passes `location.origin`. The server
  compares the signed string with the origin of `KUNAI_PUBLIC_URL`, exactly
  (a non-canonical string is refused even if it would normalise to the
  same origin, so there is one valid command per intent), and names both
  origins in the 400. `KUNAI_PUBLIC_URL` without a valid origin stops the
  server at start. A command without `origin` (an older client) gets a 400
  that says to update the client, not a decoding error.
- **Format:** only the command changes. Stored records, links and
  encodings do not; commands are never stored. The Python reference
  (`gen_vectors.py`) signs the new command, and only `command_bytes` and
  `command_body` changed in `v1.json`. The command keeps `schema: 1`: it
  is a request, not a stored record, and nothing reads old ones.
- **Not done:** binding to the instance does not stop a replay at the
  same instance within five minutes; the timestamp window and the fact
  that unpin is idempotent cover that, as before.
- **Tested:** `an_unpin_signed_for_another_origin_is_refused` (a command
  signed for A is refused at B with both origins named, and the pin stays
  at B; a differently spelled URL signs the canonical origin; a
  non-canonical signed origin is refused; an old-format command gets the
  clear error; a command signed for B works at B).
  `instance_origins_are_canonical` (kunai-core, native and wasm32). The
  existing unpin paths (CLI, browser in the M5/M6 tests) now sign origins.

## Iteration 2: repositories

### D71. Rollback detection: recording writes, and accepting a rollback
- **Defects (review):** the CLI and the browser remembered only the head
  sequences they *read*. After `kunai update` published version 2,
  `seen.json` still held 1. And after an instance was restored from a
  backup, a client that had seen a newer sequence could no longer read or
  publish that pin at all.
- **Done:**
  - **Recording:** `kunai publish`, `update` and `revoke` remember the
    sequence of the head they just published, as soon as the server accepts
    it (`Instance::record_seq`). In the browser, `retryNew` (new pins),
    `publishVersion` and `revoke` call `recordSeq`.
  - **CLI override:** `--accept-rollback` on `get`, `update`, `revoke`,
    `history` and `verify`. Without it the refusal now ends with the flag's
    name. With it, a lower sequence is accepted, the remembered sequence for
    that one pin is reset to it, and a warning goes to stderr naming the
    sequence accepted, the one abandoned, and that later versions are lost on
    this instance. Without a rollback the flag does nothing and prints
    nothing.
  - **Browser:** a rolled-back head asks `confirm()` with the same three
    facts. Accepting resets the remembered sequence for that pin; declining
    refuses as before, and is not asked again on that page load. A browser
    with no handler (none in the page modules today) always refuses.
  - The memory moved from the `Checked` wrapper onto `Instance`
    (`with_fresh`), so every read through the instance is checked, including
    the state `update` and `revoke` read before writing. `Checked` remains
    for gateways (`verify --gateway`).
  - `unpin` does not check freshness: it acts on whatever the instance holds,
    and must work on a restored instance.
- **Tested:** `scripts/m0-rollback.sh` (real binaries: publish v1, back up,
  publish v2, read it, restore, every command refuses, a refusal never lowers
  the memory, accept, publish again, a second clean client verifies) and
  `tests/browser/m0-rollback.cjs`. Both failed on the code before the fix.
  The browser test fakes the restored instance with request routing (the old
  IPNS record and head block), as the earlier rollback test did.

### D72. Version records of repositories, and versions as git commits
- **Replaced in part by D276 and D383.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Done:** schema 1 is amended in place (no instance is live). A version
  record gains `tree`, `origin` and `parents`, always present, null when
  unused. Exactly one of `content` (raw) and `tree` (dag-cbor) is set.
  `origin` may be set only on version 1; `parents` must be non-empty,
  distinct and not repeat `prev`. Verifiers accept well-formed values and
  ignore them; instances refuse records that set either
  (`VersionRecord::uses_reserved`).
- **`meta.mime` of a repository** is `inode/directory` and `meta.lang` is
  null; a single-file version may not use that type. The instructions do
  not say what `mime` a repository has; this is the shared-mime-info name
  for a directory, and it keeps `meta` one shape for both kinds.
- **`meta.git`** is always present: `id` (20 bytes) is always written;
  `author`, `committer`, `headers` and `message` are all set or all null.
  When null they are synthesized: author and committer
  `kunai <PIN@kunai> CREATED +0000` (PIN the `k51…` pin ID, CREATED the
  record's `created`), headers empty, message the title plus a newline, or
  `kunai\n` when the title is null or empty. The instructions name pin ID,
  created time and title as the inputs; the name `kunai` and the
  `@kunai` mail domain are the smallest ident git accepts.
- **The commit's parent** is the previous version's `git.id`; version 1 has
  none. The instructions list "parent" without saying which; the previous
  version is the only one a pin has. So verifying `git.id` of version n
  needs version n−1's metadata. Readers check it whenever that record is
  available (`fetch::parent_commit`), and skip only that one check when it
  is not (for example after the author unpinned it).
- **Single-file pins** map to a tree with one file `pin.<ext>`, mode
  100644. The frozen table is `git::EXTENSIONS`, keyed by the language
  `lang::lang_of` gives (markdown → md, text → txt, rust → rs, …, ruby → rb;
  anything else txt). `git.id` is computed over the plaintext, also for
  private pins, and sealed with the rest of `meta`.
- **Tested:** vectors (`rule_git_ids`, `rule_public_tree`,
  `rule_private_tree`), and `git_ids_match_real_git`, which builds the same
  files with real git (`write-tree`, `commit-tree` with the synthesized
  ident) and compares tree, subtree, chunked blob and commit IDs, for
  version 1, version 2 with a parent, and a single-file pin.

### D73. Retired index fixtures of schemas 0 and 1
- The fixtures `tests/fixtures/index-v0` and `index-v1` hold blocks in the
  old record format, which the amended schema 1 rejects by design, so their
  migration tests could no longer read anything back. With no instance
  live there is nothing to migrate from them. They and their two tests are
  removed; milestone B adds a fixture of the current (schema 2) index made
  from this milestone's commit, and tests the next migration from it.

### D74. Tree blocks, kinds, names and order
- **Replaced in part by D145, D273 and D283.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Block:** `{links, entries, sealed}`. `links` are the children's CIDs,
  always in the clear. Public: `entries` is the list, `sealed` null.
  Private: `entries` null, `sealed` the DAG-CBOR list sealed under the
  content key. One entry per link, same order.
- **Entry:** `{name, kind, size, exec, git, epoch}`. `size` of a directory
  is the sum of the sizes beneath it (so a listing can show it, and an
  instance knows a public version's total without walking it); a gitlink's
  is 0. `exec` only on files. `git` is the child's object ID. `epoch` is
  set exactly when the pin is private.
- **Kinds:** `file`, `chunked`, `dir`, `symlink`, `gitlink` as instructed,
  plus `part` (D76). Link codecs are fixed by kind: raw for file and
  symlink, dag-cbor for chunked, dir and part; a gitlink's link is not
  followed (builders write an identity-multihash raw CID of the commit ID).
  A symlink target is 1 byte to one chunk, with no NUL.
- **Names:** one segment, 1–255 bytes, no `/` or NUL, in NFC, not `.` or
  `..`, unique within a directory ignoring case. Added: `.git` in any case
  is refused, because git itself refuses such a tree (fsck) and a clone
  would write into its own metadata. "Ignoring case" is Unicode lowercase
  (`str::to_lowercase`), the closest portable rule to what case-insensitive
  file systems do.
- **Entry order (frozen):** strictly increasing by the bytes of the UTF-8
  name. Git's order (a directory compared as if it ended in `/`) is applied
  only when hashing a git tree.
- **Git modes:** 100644, 100755, `40000` for a directory, 120000, 160000.
  The instructions say 040000; that is how `git ls-tree` prints it, but the
  tree object holds `40000`, and the ID would not match git's otherwise.
- **Empty directories** are allowed in the format (the empty tree is a valid
  git tree), but `tree::apply` removes a directory its changes leave empty,
  as git does.

### D75. Private repositories: sealing and epochs
- **Replaced in part by D144, D272 and D311.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- File, chunk and symlink blocks are sealed with associated data
  `kunai/v1/file ‖ pin ‖ epoch`; sealed entries with `kunai/v1/tree ‖ pin
  ‖ epoch`. No version number or position, as instructed.
- **Deterministic nonces.** With a random nonce an unchanged file would get
  a new ciphertext and CID in every version, so every version would upload
  and store the whole repository again. The nonce is the first 24 bytes of
  HMAC-SHA256(nonce key, AD ‖ plaintext), with nonce key =
  HMAC-SHA256(content key, `kunai/v1/nonce-key`). The cost: two equal files
  of one pin, sealed under one epoch, have equal blocks, which an instance
  can see. Nothing else repeats a nonce. Single-file content blocks,
  metadata and wrapped keys keep random nonces.
- **Chunk size** is 1 MiB for public pins and 1 MiB − 40 bytes for private
  ones, so a sealed chunk is still one block of at most 1 MiB. The
  instructions' "≤1 MiB block" is kept exactly; the plaintext chunk is what
  gives.
- **Chunk lists stay in the clear** (`{chunks}`, links only). The size of a
  file is in its entry, sealed for private pins; the number of chunks still
  shows a private file's size to within a chunk.
- **Epochs:** each entry records its child's epoch. After a revocation new
  and changed blocks use the new epoch, unchanged ones keep theirs. The
  root tree is always sealed under the version's `enc.epoch`, so a reader
  knows the root's epoch from the record; `tree::apply` reseals the root
  (one block) when the epoch moved even if nothing else changed.

### D76. Chunk lists and large directories
- **Replaced in part by D314.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Chunk lists:** a file is `file` if its size is at most one chunk and
  `chunked` otherwise. A chunk list holds at most 16384 links (about 670 KB).
  Frozen shape: a list over n ≤ 16384 leaves links them directly; over more,
  its children are full subtrees of 16384^(h−1) leaves, the last partial,
  where h is the least height with 16384^h ≥ n. The shape follows from the
  size, so a reader checks it and finds the chunks of a byte range by
  arithmetic (`tree::chunk_leaves`). No file-size cap. The vectors check the
  rule with a 4-byte chunk and a fanout of 3; the Python generator
  implements the same parametric rule.
- **Large directories:** the instructions ask for one block per directory
  and no file-count cap; a directory of a few thousand long names does not
  fit in 1 MiB. Such a directory is split into `part` entries under an index
  block (recursively if the index is too large). A part entry is named by
  the first name in its block, sums its sizes, and has a zero git ID. The
  split points are a builder convention (a name whose SHA-256 starts with
  `00` and a byte below 64, about one in 1024, or before 768 KiB of
  entries), content-defined so that adding one name changes one or two
  parts. Verifiers accept any split whose parts are in order and named by
  their first entry. Looking up one name opens only the parts on its way;
  computing that directory's git ID (or checking case-insensitive
  uniqueness across it) reads all of its parts, so those costs are
  proportional to that directory, not to the repository.

### D77. Verifying one path
- `tree::resolve` checks, from a root, only the blocks on one path: each
  block's hash and encoding, its entries' rules, and that each directory's
  git ID and size match the entry naming it (the root's git ID is returned
  for the caller to check against `git.id`). `tree::read_file` checks each
  chunk's hash and size and the file's blob ID, streamed. `read_range`
  checks the hashes of the chunks it reads; a byte range cannot check the
  blob ID, which covers the whole file.
- `tree::apply` builds a new root from an old one and a list of changes,
  reading and rewriting only the directories on changed paths; a test
  (`updates_touch_only_changed_paths`) pins this at four reads and four new
  tree blocks for a deep change in a 1,000-file repository, public and
  private.

### D78. Held blocks with counts replace per-version reference rows (schema 3)
- **Replaced in part by D143.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Schema 2 kept one `refs` row per block per version. A repository version
  would add a row per file, so a version with one changed file would write
  10,000 rows. Schema 3 keeps one `held` row per block per pin with a
  `count` of what keeps it inside that pin: one per live version naming it
  as its content or root tree, one per link from another held data block,
  and one for a record (version record or head) that is it. Holding a new
  block adds one to each of its links, so a publish touches only new
  blocks and their direct links; references follow links instead of
  being listed per version.
- Version records stay held until the whole pin is unpinned (the history
  stays walkable, as before); the head is held while it is current.
- The 2→3 migration turns every `refs` row into a held root (count = rows,
  `data` = it was content), with sizes NULL; the server fills sizes from
  the block store at startup and recomputes per-pin usage
  (`gc::backfill_sizes`). Test: `migrates_a_schema_2_index`, from a real
  index written by the previous release (`tests/fixtures/index-v2`).

### D79. Staged upload, then publish naming the root
- A repository version is uploaded in batches (`POST /api/v1/stage`, at
  most 64 blocks and 16 MiB + 64 KiB a request, signed by the pin key over
  the list of CIDs and bound to the instance origin), then published with
  a version record whose `tree` names the root and no `content`. The
  publish body is unchanged; only the stage route takes a larger body.
- `POST /api/v1/have` answers which of up to 10,000 CIDs the pin holds and
  which it has staged, separately: a held block's subtree is complete, a
  staged one's may not be (an upload cut short), so a client walks down
  from the root and stops only at held blocks. The answer covers this pin
  only; a block another pin holds must still be uploaded by this one, so
  the instance never reveals what other pins store.
- A publish may use only blocks the pin holds or staged; anything else is
  `missing_block`, worded the same whether or not the block exists.
- Staged blocks expire after `KUNAI_STAGED_TTL_SECS` (default one day) and
  are deleted unless something holds them. A pin may have at most its
  plan's `bytes_per_version` staged at once.

### D80. Releasing blocks: a queue, run in bounded steps
- **Replaced in part by D207, D225 and D258.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- An unpin only queues work: `dec` for one version's body, or `drop` for a
  whole pin. A `dec` that takes a data block's count to zero reads that
  block, queues `dec` for its links and frees it; a `drop` removes up to
  1,000 of the pin's rows a step. A freed block is deleted from the store
  and Kubo once no pin holds or stages it, under the block's lock (D65).
  The queue is in the index, so the work survives a restart.
- The unpin request runs up to 2,000 steps before answering (enough for
  every version of a single-file pin and for typical repository versions),
  and a background loop does the rest, woken after each unpin and every
  minute. Unpinning a version costs the blocks only it used plus the
  entries of the directories on its changed paths.
- Kubo: blocks kunai pins directly (records, single-file content) are
  unpinned and removed one by one; repository blocks are removed with one
  `block/rm` per 500. Cached block URLs are purged as blocks are deleted.

### D81. Kubo for repositories
- **Replaced in part by D207.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- New blocks of a version go to Kubo in batches with one `block/put` per
  codec and up to 256 blocks or 16 MiB, unpinned; then the root tree is
  pinned recursively, with `pin/update` from the previous version's root
  when there is one (Kubo walks only what differs). Records stay pinned
  directly. A version's root is unpinned when the version is unpinned and
  no other live version (of any pin) has the same root.
- Provide strategy: unchanged, `Provide.Strategy pinned` with the sweep
  provider (Kubo 0.39+). It announces every block under a pinned root,
  which for a large repository is many CIDs, but the sweep provider
  batches them by keyspace region, and announcing only roots
  (`roots`) would make individual files unfindable by CID on the network.
  An operator with very large repositories can switch to `roots` in
  `deploy/kubo-init/001-kunai.sh`.

### D82. Checking a tree at publish
- **Replaced in part by D152, D220 and D237.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- The walk starts at the root and opens only blocks the pin does not
  already hold with known stats. For each checked block the server stores
  its stats (`tree_stats`, per CID and privacy): kind, files and bytes
  below it as a snapshot counts them, the largest file, and for public
  pins the git ID it was checked against. A new directory block's entries
  are then checked against its children's stats without reading the
  children. Public: names, order, case-insensitive uniqueness, kinds,
  codecs, sizes, git blob and tree IDs, and the version's commit
  (`check_tree_git`, parent = the previous version's `git.id`). The server
  now also checks a public single-file version's commit.
- A directory split into parts is read whole when it changes (its git ID
  covers every entry), so that cost follows the directory, as in D76.
- Private: only structure and sizes are visible. Tree blocks must have
  sealed entries; chunk lists' leaves must be full 1 MiB sealed blocks but
  the last. Files are counted as raw blocks and chunk lists directly under
  tree blocks (symlinks count as files, as in the plans); bytes are sealed
  sizes (40 bytes a block more than the plaintext).
- Chunk lists: the server takes one level, at most 16,384 chunks (files up
  to 16 GiB). The protocol allows deeper lists; a server that needs them
  can extend the walk. No shipped plan allows files near that size.
- `gitlink` entries and `origin`/`parents` stay refused until git support.

### D83. Plans
- Limits are instance policy in a TOML file (`KUNAI_PLANS`), documented in
  docs/plans.md; without one the built-in `free` and `pro` apply and
  `free` is the default. A plan that leaves a limit out has no such limit,
  so a self-hoster can define unlimited plans.
- The instructions give no `live_bytes_per_account` for free; free gets
  1 GiB (four pins at the per-pin limit), which matters only for pins a
  free account chose to link. Upload budgets: free 250 MiB burst and
  100 MiB an hour; pro 5 GiB burst and 2 GiB an hour (bursts sized to a
  full live pin, slow refill). A per-address upload bucket (2 GiB burst,
  1 GiB an hour by default) sits beside them; the disk high-water mark
  still refuses new pins, and now new pins' staging too.
- Usage counts each held block once per pin (records included); account
  usage is the sum over linked pins, computed per request from the
  per-pin totals (cost proportional to the account's pins).

### D84. Enforcement never deletes
- A publish is refused if it would take the pin over a limit; the error
  is `403 plan_limit` and names the limit, the plan, the allowed value and
  the current value. Because the check is "after this version", a pin
  already over a live-bytes limit (a downgrade, or a plan file edited
  down) refuses every new version: it is read-only. Nothing is deleted,
  and reads, unpins and revocations never check plans. Test:
  `plans_limits_and_downgrade`.

### D85. Accounts and claims
- **Replaced in part by D247 and D391.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- An account is the seed's profile key, written like a pin ID. A pin is
  linked to an account by a claim (`POST /api/v1/claim`) signed by both
  the pin key and the account key over the same bytes, bound to the
  instance origin and timestamped; `unclaim` unlinks the same way. No pin
  is linked unless its author asks (`kunai claim`, `publish --account`):
  "opt-in, off by default" is read as per pin. A claim may come before
  the pin's first version, so an account's plan applies from the first
  upload. Unpinning a whole pin removes its claim.
- Operators assign plans to accounts (`kunai-server plan set`); an account
  with no assignment, and every unlinked pin, gets the default plan. A
  plan name removed from the file falls back to the default.

### D86. Denying repository versions
- Denying a version (`kunai-server deny <version cid>`) denies its record,
  its root, and every block of its tree that no other live version of any
  pin uses (found by walking the pin's live versions: an operator command
  may read a pin's trees). A file shared with another version stays
  served for that version; to take a shared file down everywhere, deny
  its CID. Denying a pin denies the pin as before.

### D87. Reindex of repositories
- `reindex` walks each live version's tree from the block store to rebuild
  the pin's held rows with the same counts as the live index (test:
  `reindex_backup_and_deny_handle_trees`). It does not recompute the
  `files` and `bytes` columns of repository versions (left NULL) or the
  check stats; the next publish rereads what it needs. Claims and account
  plans are not in the block store and come from backups.

### D88. URLs for paths in a repository
- The instructions name a path "under a pin or version" without a form.
  A path follows the version part of any link: `/files/<path>` (page or
  bytes by `Accept`, like the bare link), `/raw/<path>` (bytes), plus
  `/ls[/<path>]` for the JSON listing and `/bundle` for the tar. A fixed
  word before the path keeps every path apart from the existing `/raw`
  and `/v/<n>` forms, whatever the file names.
- Names are percent-encoded with everything but `A-Z a-z 0-9 - . _ ~`
  escaped; `links::parse` decodes and checks every name. Tested in
  `link_forms` (native and wasm32). Link syntax is not a block encoding,
  so it has unit tests, not test vectors.

### D89. The server never reads a private repository
- **Replaced by D152.**
- Iteration 1 let the server decrypt a private single file for a `?k=`
  link. Doing the same for repositories would put file names and git IDs
  of private content in the server's memory, its responses and possibly
  its logs, against the new rule that they never appear outside sealed
  data. So for a private repository `/raw`, `/ls` and `/bundle` answer 403
  `private_repository` even with `?k=`, and the page is a shell with no
  names: the browser opens it from `#k=` (or the owner's key on the
  device), the CLI from either key form. Single-file pins keep `?k=`.

### D90. Which repository files are text
- **Replaced in part by D342.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- "Text files are text/plain" needs a rule a server can apply to a byte
  range without reading the whole file. A file is text when it is one
  block (kind `file`, at most 1 MiB) or a symlink target, and its bytes
  are UTF-8 without NUL (`tree::is_text`). A UTF-8 file over 1 MiB is
  served as a binary attachment; the CLI and secret scanning still treat
  it as text.
- Pages render text by the file's name (`lang::by_name`), else by content;
  everything goes through kunai-render's escaping and sanitizing. A text
  file of type HTML or SVG is shown as highlighted source, never rendered.
- One range answers at most 16 MiB (`MAX_RANGE`); a longer one gets its
  first 16 MiB as a shorter 206, which HTTP allows.

### D91. Caching of repository routes
- **Replaced by D152 and D200.**
- "Only block-by-CID routes are immutable; path routes are not publicly
  cacheable". Every repository route (path, listing, bundle, and the bare
  link of a repository version) is `private, no-cache` (`no-store` with a
  key). The `/raw` of a fixed single-file version (`/v/<cid>/raw`,
  `/p/<pin>/v/<n>/raw`) stays immutable, as iteration 1 and its
  canonical-URL tests have it: it names one content block, is purged with
  the version, and is not a path route. Departure: these two single-file
  routes are immutable although they are not `/api/v1/blocks/<cid>`.

### D92. Bundles
- `/bundle` streams a GNU tar (ustar headers, `././@LongLink` for paths
  and link targets over 100 bytes) written by hand, so files of any size
  stream chunk by chunk without a dependency. Entries sit under
  `<last 8 characters of the pin id>-v<n>/` so extracting never scatters
  files. Owner and group are 0, mtime is the version's `created`.
  Gitlinks are left out. A bundle reads the whole version, which is the
  point of a bundle; it is a read, not a publish, update or unpin path.
- A failure while streaming (a denied or missing block, a hash mismatch)
  ends the stream with an error, after the 200 status was sent.

### D93. Reading a working directory
- `.gitignore` files are honoured with git's rules through the `ignore`
  crate (ripgrep's), in every directory, without a `.git` directory.
  Global excludes, `.git/info/exclude` and `.ignore` files are not read:
  what is published should not depend on the machine. `.git` is skipped
  at every depth, matching `check_name`, which refuses the name.
- Names are normalized to NFC (macOS file systems may hand back NFD);
  non-UTF-8 names are refused with the path. Two names that differ only
  in case are refused by `build_dir`. Sockets, FIFOs and devices are
  skipped with a note. Empty directories are left out, as git does.

### D94. Updates from a directory reuse unchanged subtrees by git ID
- An update builds the local tree's git IDs first (local hashing only),
  then walks the current version from the root, opening a directory only
  when its git ID or size differs from the local one; a matching file or
  directory keeps its entry and CID unread. So an update reads and
  uploads in proportion to the change, and a private pin's unchanged
  blocks keep the epoch they were sealed under, even right after a
  revocation (a fresh build would reseal everything under the new epoch
  and upload the whole repository).

### D95. `get -o` and other CLI reads
- **Replaced in part by D281.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- `get -o <dir>` refuses an existing path, writes to
  `<dir>.kunai-partial-<pid>`, and renames once everything is checked, so
  a failed or interrupted get never leaves a tree that looks complete.
- `get <link>` on a repository prints the listing of the directory a link
  names, or the bytes of a file; `-o` on a file path writes that file.
- `history --path` treats a path missing in a version as `absent` (before
  it first appears) or `deleted`; a version whose root is no longer stored
  is `removed`. `diff` defaults to the linked version and the one before;
  hunks are shown only for text files of one block on both sides.

### D96. Browser verification of repository paths
- **Replaced in part by D210.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- The wasm module exposes a `Repo` object holding the verified records
  and the blocks fetched so far. `resolve(path)` and `read(path)` run the
  same `kunai-core` code as the CLI and answer `{need: [cids]}` until they
  have every block on the path; JavaScript fetches those (eight at a time)
  and hands them back, and each is hash-checked on entry. `read` names all
  chunks of a large file at once once its chunk lists are in, so the
  chunks are fetched in parallel.
- The panel checks that the server-rendered listing names exactly the
  verified entries (rows carry `data-name`). Files over 1 MiB of public
  repositories are not read in the browser; their entry is verified and
  the download comes from the server's raw route.
- Blocks are fetched with the browser's default cache (they are
  immutable), unlike records, which are fetched with `no-store`.
- Bundle size: the wasm module grew from 1,577,403 to 1,825,843 bytes, most
  of it Unicode normalization tables for name checks and the tree reading
  code. Not optimized this session.

## Iteration 2, session 2: the git bridge

### D97. Plan checks on every path that changes a pin's plan without a publish
- **Defect (review):** an account capped at 8 MiB could publish a 5 MB
  repository, unlink it, and repeat: unclaim deleted the claim without a
  check, and a claim that moved a pin to another account did not check the
  receiving account.
- **Rule:** a pin may change plans only if everything it holds fits the new
  plan: `file_size` (its largest live file), `files_per_version` and
  `bytes_per_version` (its largest live version), `live_bytes_per_pin` (what
  it stores) and, for a claim, `live_bytes_per_account` (the receiving
  account's other pins plus this one). The refusal is a 403 `plan_limit`
  naming the plan and the limit, with what to do: "Unpin versions until it
  fits, or keep it linked" (unclaim), or "... or ask the operator for a
  larger plan for that account" (claim).
- **Every path found where a pin's plan can change without a publish:**
  | Path | Covered by |
  | --- | --- |
  | `unclaim` of a linked pin | checked against the default plan |
  | `claim` of an unlinked pin | checked against the account's plan and total |
  | `claim` moving a pin between accounts (signed by the pin key and the new account's key) | checked against the receiving account's plan and total; the account it leaves only shrinks |
  | `claim` into the account a pin is already linked to | a no-op for plans: not checked, so a pin that is over after a downgrade can still be relinked |
  | Operator `plan set` on an account (downgrade) | unchanged, as instructed: the pin becomes read-only, nothing is deleted (D85) |
  | Operator edits the plans file, or removes a plan (its pins fall back to the default) | operator action, same as a downgrade: read-only, nothing deleted |
  | Restore from a backup | restores the claims table with the blocks: no plan change |
  | `reindex` | rebuilds blocks and versions, leaves `claims` untouched: no plan change |
  | Unpinning a whole pin | removes its claim, as before; the pin holds nothing |
  The pin and the account are both locked for the check and the write, so
  two claims into one account cannot both fit against the same total.
- **Unpublished claims:** a claim for a pin with no published version links
  it, but `account_usage` counts only pins that exist and are not removed,
  so it is not one of the account's pins until its first version.
- **Not closed (pre-existing):** a publish takes only its pin's lock, so two
  publishes of two pins of one account at the same moment can both pass the
  account total. The overshoot is at most one version and is not a parking
  bypass. Staged (unpublished) blocks are not counted in a move; they expire
  within a day.
- **Fixture note:** the review's reproduction needs five *distinct* 1 MB
  files. The first version of the test fixture made identical files (its
  XOR only changed bits a multiply discards), which deduplicated to 1 MB and
  hid the bypass; the fixture now offsets each file.

### D98. Preflight: one load-sensitive test
- The first `verify.sh all` of this session failed once, in
  `republishing_is_bounded_concurrent_and_stalest_first` (M3): it saw 4
  IPNS puts in flight where the bound is 3. kunai bounds the puts with
  `buffer_unordered(3)` and drops a put that times out; the fake Kubo in
  the test counts a put as finished only when hyper notices the dropped
  connection, which lagged while another build loaded all four CPUs. The
  test passed five times alone and the whole gate passed when rerun
  without a parallel build. No code changed; recorded here so a later
  failure under load is recognized.

### D99. The remote helper's capabilities: `fetch`, `push`, `option`
- **Replaced in part by D267.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Read `gitremote-helpers(7)` and git's `transport-helper.c` first. The
  choices:
  - **`fetch`**, not `import`: `import` goes through `git fast-import`,
    which writes commits from its own fields and cannot reproduce every raw
    commit byte (a `gpgsig` or `mergetag` header, an unusual author line).
    With `fetch` the helper writes the objects itself, so their bytes, and
    therefore their IDs, are exactly the ones kunai's records commit to.
  - **`push`**, not `export`: `export` gets a `fast-export` stream, which
    also loses raw commit bytes (it re-encodes signatures and drops
    unknown headers). With `push` the helper reads the commits from the
    repository through `git cat-file` and stores their fields as raw bytes.
  - **`option`** for `verbosity`, `progress` and `dry-run` (a dry run
    checks and builds everything and sends only read requests). Other
    options answer `unsupported`, as the protocol allows.
  - Not **`connect`/`stateless-connect`**: kunai is not a git server and
    does not speak the pack protocol; the helper is the only place git
    objects exist.
  - Not **`check-connectivity`**: git then checks connectivity itself after
    the fetch, a second check on top of the helper's own.
- `list` reports `refs/heads/main` and `@refs/heads/main HEAD`; `list
  for-push` reports the pin's latest version's commit (empty for a pin
  that does not exist yet). A fetch answers `lock <.keep file>` so git
  holds the new pack until its refs are updated.

### D100. URL forms
- **Replaced in part by D152.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- `kunai://<host>/<pin>` uses HTTPS, except loopback hosts, which use HTTP
  so tests and a local instance work without a certificate. Any other
  scheme is given explicitly: `kunai::http://host:port/<pin>` (git passes
  the part after `kunai::` to the helper). A `/p/` before the pin ID is
  accepted so a browser link works.
- A link key may be in `KUNAI_LINK_KEY` or in the URL as `#k=<key>`. The
  fragment form is convenient but ends up in `.git/config`; the README
  recommends the variable. Either way the key is used only locally.
- `KUNAI_GATEWAY=<url>` switches reads to an IPFS trustless gateway. An
  environment variable, not a URL form, so that the same remote URL works
  with and without a gateway, and so the determinism test can compare two
  clones of one URL.

### D101. `main`, removed versions, and shallow history
- **Replaced in part by D267.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- `main` names the newest version whose content is still stored, the same
  rule as the web client (fix "should 6"). A push still builds on the
  pin's real latest version: `list for-push` reports it.
- A removed version cannot be fetched, so its child commit is written to
  `$GIT_DIR/shallow` by the helper (git reads the file after a fetch). An
  experiment with a minimal helper confirmed clone, `fsck` and later
  fetches all work with a helper-written shallow file. Versions older
  than a removed one are not fetched even when their content still exists:
  git history must be connected below a shallow commit only if it is
  fetched at all, and the simple rule is "history starts after the most
  recent removal".
- If every version was removed, the clone fails with that message.

### D102. Verification and writing
- **Replaced in part by D120 and D332.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Nothing reaches the repository before it is checked: objects go to a
  temporary pack that is deleted on any error, and `git index-pack` runs
  once at the end. A large file is streamed into the pack while its chunks
  are hash-checked one by one; its blob ID is checked at the end, before
  the pack is indexed. (Tested by corrupting a block in the server's
  store: the fetch fails and the repository has no object, pack or ref.)
- Objects are written whole, zlib level "fast", no deltas: the pack is a
  transfer file, and `git gc` repacks it. Performance work is session 3.
- The tree check compares the computed tree ID *and* size with the
  parent's entry, so a part split cannot hide or duplicate an entry.
- Parallelism: 16 concurrent block requests (threads, blocking HTTP), a
  tree level at a time across every version being fetched. Retries: three
  attempts for 5xx and connection errors; a 429 waits for `Retry-After`
  (capped at 60 s) or 2 s.
- Requires git 2.36 or later (`cat-file --batch-command`).

### D103. Push: what a version gets from a commit
- Author, committer, extra headers and message are stored as raw bytes
  (they are already fields of `meta.git`; no record format changed). The
  title is the commit's subject line, cut at 200 characters, so version
  lists read naturally; it is not part of the commit ID. `created` is the
  time of the publish, not the commit date: it orders versions and is
  covered by the pin's signature, while the commit date is in the
  committer line and survives the round trip.
- `kunai-core` gained `git::parse_commit` (the inverse of `commit_body`,
  refusing anything that does not re-encode to the same bytes) and
  `build::prepare_publish_commit` (`prepare_publish_tree` with the fields
  given). `finish` now refuses a version record over the record cap with a
  message, which a long commit message or a large signature can reach.

### D104. Push: all-or-nothing checks, then publishes in order
- **Replaced in part by D116 and D271.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Every commit is parsed, checked and built, the plan is checked for each
  version and for the total the pin lacks, and each version record is
  prepared once as a dry run, before the first staging request. So a
  refusal of the last of ten commits publishes none of them.
- What remains possible after the checks: the instance refusing for a
  reason the client cannot see beforehand (a concurrent publish, a rate
  limit that outlasts `KUNAI_PUSH_WAIT`, a plan changed by the operator in
  between). Then the versions already published stay, and a second push
  continues from them (tested by cutting a push short with a zero wait).
- A force push is refused even when git would allow it (`+`): kunai
  history is never rewritten. A push of what the pin already has is a
  no-op.
- One version per commit, published in order, so pacing is per request:
  the helper does not sleep between commits unless the instance answers
  429. The instance sends no `Retry-After` today; the helper honours one
  if sent, else backs off from 0.5 s to 30 s.

### D105. Push: new pins and pins made elsewhere
- **Replaced in part by D108, D152 and D279.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- A new pin: the URL must name a pin the seed makes (any index the CLI's
  `index_of` finds, so a user can pick a fresh index with the CLI or the
  library). Only one parentless commit is accepted, as instructed; the
  message names `kunai publish <dir>`. It was public unless
  `KUNAI_PRIVATE=1` (changed by D107); a new pin pushed by git is not linked to an account (link it with
  `kunai claim`).
- Pins made in the browser are single-file pins: the browser has no
  repository publishing. A push to one is accepted when every commit keeps
  exactly the pin's one file (`pin.<ext>`, 100644) and its text is valid,
  and the version keeps the pin's title, media type and language. Turning a
  single-file pin into a repository is refused: a pin keeps its kind. Tested
  end to end in headless Chromium (`tests/browser/s2-git.cjs`) with the
  browser's own key exported as text.
- A push to a pin whose latest version was removed was refused as not a
  fast-forward (git does not have the removed version's commit). Handled
  since D108.

## Iteration 2, session 3: bulk transfer and benchmarks

### D106. Preflight: one test that failed by chance
- `scripts/verify.sh 3` failed on unmodified code in
  `serving_repository_paths`: "no names of a private repository" looks for
  the directory name `s0` anywhere in the page, and the page holds the
  pin's random ID, which contains "s0" in about 1 run in 27. Shown with
  the unmodified binaries: a pin whose ID contains `s0` matches, and
  matches nowhere once the ID is taken out. The product was right; the test
  now removes the ID before looking. Everything else passed.
- The first final `verify.sh all` of the session failed the same way in a
  test this session had added: it assumed pin index 7 was free, and the
  index of its other pin comes from a counter all tests in the process
  share. Forcing the collision reproduced the failure; the test now picks an
  index its own pin does not use.
- The next runs found three more tests at fault, not the product. Two
  expected Kubo to be rid of every block at once, which D119 changed; they
  now wait, with a deadline. One looked for the three letters "sub" in two
  megabytes of ciphertext, which hold them by chance about once in eight
  runs (10 of 120 when counted); it now looks for long names, none of which
  appeared in those 120 runs.

### D107. A new pin from `git push` is private by default
- **Replaced by D152.**
- `KUNAI_PUBLIC=1` makes it public. `KUNAI_PRIVATE=1`, the old switch, is
  still read and wins when both are set: the mistake that cannot be undone
  is publishing.
- The push output (hidden by `-q`) names the visibility. It does not print
  the share link, which holds the key: push output ends up in CI logs. It
  names a new command, `kunai link <link>`, because the only command that
  printed a link for an existing pin was `kunai revoke`, which replaces it.

### D108. Pushing after the latest version was removed
- **Replaced by D271.**
- The version record of a removed version stays, and holds its commit ID,
  so the next version's parent is known. What is missing is git's side: it
  refuses a push unless what `list for-push` names is an ancestor of what
  is pushed. The helper therefore names the newest version that remains,
  unless this repository has the removed commit and it does not descend
  from that version here (a shallow boundary); then it names the removed
  one.
- Commits made on the remaining version are re-parented onto the removed
  one, since a version's commit ID is computed with the previous version's
  commit as parent (a format rule, not changed). The alternatives were a
  format change, or asking the author to fetch a commit nobody serves.
- Consequences, all said in the push output: new commit IDs, `gpgsig`
  headers dropped (they sign the old parent), and `git reset --keep
  <remote>/main` to move the local branch. Git learns the new ID through
  the helper protocol's `option new-oid`, so the remote-tracking branch is
  right.
- The new version is built from the newest version that remains, so
  unchanged files are neither read nor sent again. Before, a removed latest
  version meant building from nothing.

### D109. `Retry-After`
- **Replaced in part by D137.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- On every 429, from the bucket that refused: the time until it holds
  enough. A request larger than the bucket is told when the bucket is full;
  it can never pass, and the client gives up at its limit.
- One wait-and-resend loop (`kunai_cli::pace`) serves the CLI and the git
  helper. It honours the header in full (the helper capped it at 60 s
  before), rebuilds signed commands for every attempt (they expire after
  five minutes), and fails at once when the wait would exceed `KUNAI_WAIT`
  (per request, default 900 s; `KUNAI_PUSH_WAIT` for a push).
- The browser does not wait: it shows the refusal, as before.

### D110. The benchmark harness
- `scripts/bench.sh` drives the real binaries from outside: `kunai`, `git`
  with `git-remote-kunai`, `kunai-server`, Kubo v0.41.0 offline in Docker.
  A fresh instance and a fresh Kubo per first publish, so no publish finds
  another's blocks; the other operations run on the last instance.
- Repositories: pallets/flask, golang/go and rust-lang/rust, each at one
  pinned commit fetched with `--depth 1`; the files are exported byte for
  byte, without `.git`. rust-lang/rust has 13 submodules; an export
  leaves empty directories there, which kunai, like git, does not store.
- Limits are configured higher for the benchmark, not switched off: the
  defaults (20 writes, then 12 a minute, per pin) would make every first
  publish a measurement of the rate limiter. What the defaults cost is
  reported separately in docs/performance.md.
- The git baseline is git's own `git http-backend` behind a 130-line
  loopback server (`scripts/bench/git_http.py`), so nothing had to be
  installed.
- `git clone` of kunai is measured on a pin with one version, and git's
  with `--depth 1`: both transfer one snapshot.
- Server CPU, peak memory and Kubo's CPU come from `/proc`. Request
  counts, Kubo calls and the time in them come from `GET /api/v1/stats`,
  which exists only with `KUNAI_STATS=true`. Work an operation leaves
  running after its answer counts towards its CPU, not its time.
- Seconds in Kubo calls are summed over calls, so concurrent calls can add
  up to more than the wall time.

### D111. Streams are CARv1
- CARv1 is a list of length-prefixed blocks after a small header: about 40
  bytes of overhead per block, decodable as it arrives, and what IPFS
  gateways serve, so one reader (`kunai_core::car`) does for both. A
  packfile or a format of our own would need git IDs or a new specification
  and could not come from a gateway.
- The writer and reader are ours (200 lines): they check hash, codec and
  size of each block as it is decoded, so nothing downstream sees an
  unchecked byte.
- CAR and the endpoints around it are transfer formats. No record or block
  changed.

### D112. One stream per version, by difference
- **Replaced in part by D284.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- The stream is of one version, never its history: a clone of ten versions
  asks for ten streams, each with `have` naming the version before it. It
  keeps one rule on the server ("this version, less that one") and lets a
  removed version in the middle be skipped.
- `have` names a version of the same pin, not a list of blocks: git clients
  know which commit they have, not which blocks. The server compares the
  two trees level by level and never reads an equal subtree.
- A client that names a version it does not fully have only hurts itself:
  the missing blocks are fetched singly.
- All chunks of a changed large file are sent, because the helper and the
  CLI keep files, not chunks.
- The instance leaves denied blocks out rather than refusing the whole
  stream: the same version stays readable by path, and the client learns
  the reason from the single request it then makes.

### D113. Streams as a resource
- **Replaced in part by D152.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- A stream holds a connection, a compressor and read-ahead for as long as
  the client reads, so they are counted: 64 at once, 16 per address. A
  refused client still has the per-block routes, so a limit costs it speed
  and not access; that is also why the answer is 503 and not 429.
- Reads were never rate-limited per request and still are not.
- Not publicly cacheable: a purge cannot name every stream that holds a
  block denied later (as D91 for other whole-version routes).
- zstd level 1 for public pins, none for private ones. Ciphertext sealed
  per block does not compress.
- The response has no overall time limit, as other streamed answers; the
  idle limit ends a stalled one. Uploads are exempt from
  `KUNAI_REQUEST_TIMEOUT_SECS` and have limits of their own.
- A stream that fails partway ends with a transport error, never a clean
  end, and the client in addition misses what was not sent.

### D114. How clients read a stream
- Blocks go to an unnamed temporary file next to the destination, not to
  memory: a version may be larger than memory. The verifying readers run
  unchanged on top and wait for a block until it has arrived, so checks are
  the same however a block travelled.
- A source can only send blocks reachable from the version asked for, in an
  order in which each is linked by an earlier one; anything else ends the
  stream. So a hostile source cannot fill the disk beyond the version.
- Any failure falls back to single requests. `KUNAI_TRANSFER=stream` turns
  the fallback off, for tests and measurements.

### D115. Staging from a stream
- The signed command names the list of blocks, as for `stage`, but the list
  now travels in the CAR's `roots`, and the command in a header, so that
  the signature, the pin's plan and the stream limit are checked before
  the first block is accepted. CARv1 gives `roots` no meaning of its own.
- One request takes one rate token, whatever it carries: the per-pin rate
  exists to bound signature checks and commits. The upload budgets count
  every byte, as before, and since a token now admits more blocks there is
  a cap on blocks staged and unpublished (from the plan's file count).
- Not all or nothing: staged blocks are private to the pin until a publish,
  and keeping finished groups is what makes an upload resume.
- Clients use it only for more than one batch; a small update stays one
  `stage` request.

### D116. Batch publish
- **Replaced in part by D269 and D271.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- One transaction, one head record, one IPNS record. The intermediate head
  records a commit-by-commit push would make are never made; `seq` rises by
  one per batch, which the head rules allow (higher, not consecutive).
- Every version must chain from the pin's current head, and a batch cannot
  create a pin: it is a push of several commits, not an import path. The
  first version of a pin is still published on its own.
- New trees of the whole batch are walked together, each block once.
- The cap (100 versions, 16 MiB of records) bounds the work under the pin's
  lock. The git helper splits a longer push.
- A push of several commits therefore succeeds or fails as a whole up to
  that size; before, it could stop between commits.

### D117. The secret scan looks for literals first
- Profiling the medium repository showed the client-side scan taking about
  75 of the 87 seconds of a first public publish: eleven patterns tried on
  every line by a small regex engine (chosen for the size of the wasm).
- Every pattern needs one of a few fixed strings. One pass over the text
  finds the lines holding one, and only those lines meet that pattern's
  regex. The rules are unchanged. That the findings are too is shown three
  ways: a test generates texts from every rule's own pattern, checks that
  each match holds one of the rule's literals (the one assumption made), and
  compares the scanner with every pattern on every line, on altered copies
  too; a second test does so on fixed cases; and the old scanner, built from
  `b36c7b6`, and the new one gave the same 26 findings on the 82,628 files
  of the three benchmark repositories.
- Files are scanned, hashed and built on all cores in the CLI. The browser
  runs the same scan on one.

### D118. The publish check reads ahead
- **Replaced in part by D122.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- The walk still checks blocks one at a time and in order. What changed is
  that it looks up and reads the next blocks of its queue together (up to
  512 blocks or 32 MiB, 32 reads at once), and that new blocks go to Kubo in
  four requests at a time. A block missing from the head start is found
  missing at its turn, with the same error as before.
- A version with the same tree as the one before it is no longer pinned
  again: Kubo walked the whole tree to find nothing to do.

### D119. Replaced head records are deleted in the background
- **Replaced in part by D122 and D207.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Before (D21):** a publish deleted the head record it replaced before
  answering. Kubo's `block/rm` first walks every pinned tree to see whether
  the block is in use, so each publish cost time in proportion to
  everything the node pins (0.15 s with one medium repository).
- **Now:** the publish removes the pin's row for it, so kunai stops serving
  it at once, and queues the bytes. The background loop deletes them within a
  minute. Until then a peer can still fetch that record from Kubo by CID.
- This moves the cost, it does not remove it. Kubo walks once for every
  block it deletes, also when one request names many (measured,
  docs/performance.md), and pin calls wait during the walk. So a publish
  that meets the background delete stalls, and a busy instance could queue
  more walks than fit in a minute. Not walking needs another way to delete
  from Kubo, which was left for a decision (REPORT.md).
- Because of that, deletes go to Kubo 16 blocks at a time for at most five
  seconds of a step; the background loop finishes the rest one block at a
  time, starting at once. An unpin so answers in time on a node with many
  pins. Before, it could outlast the client's 60 seconds.
- A block leaves the queue of freed blocks and enters the one of deletions
  Kubo still owes (`kubo_unpins`) in one transaction, and leaves the second
  when Kubo has answered. Before, a server killed between the two left the
  block pinned in Kubo with nothing recording it. The second queue is now
  also worked off at start, not only by the republish cycle. A test kills
  the real binary with deletions pending in each queue and starts it again.
- A revoke still deletes the old head before it answers: there the point is
  that the old wrapped keys go away. An unpin still starts deleting before
  it answers.

### D120. The git helper's local work
- Push asked git for the size of every file in the tree, one question and
  answer at a time, to check the plan limits: 17,000 round trips for a
  ten-file change. Questions now go out 500 at a time, and so do the
  "does git have this object" ones of a fetch.
- Objects are verified, opened and compressed on all cores and written in
  order. The compressor is zlib-rs, a Rust port of zlib-ng, at the same
  level (1) as before.
- The temporary pack is no longer synced to disk. `git index-pack` reads it,
  hashes every object again, and writes and syncs its own copy; the
  temporary one is deleted.

### D121. No delay on the server's sockets
- The harness showed stream fetches of a small change taking either 0.04 or
  0.08 seconds. A streamed answer leaves in several small writes, and
  without `TCP_NODELAY` the last one can wait for the client's delayed
  acknowledgement. The server now sets it on every connection.

## Iteration 2, session 4: Kubo off the request path

### D122. Kubo follows, through a durable queue
- **Replaced in part by D207.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Before (D53, D65, D119):** a publish put its blocks into Kubo and pinned
  them before it answered, and answered 503 when Kubo did not. Unpin,
  revoke and deny called Kubo too, with their own retry table.
- **Now:** kunai answers from its own store and index. What Kubo has to be
  told is a row in the table `kubo_queue`, written in the same SQLite
  transaction as the change. So a server killed at any point either did not
  make the change or still knows what it owes Kubo.
- **Operations:** `import` (the new blocks of some versions, then their
  pins), `sync` (a whole pin, for `resync-kubo`), `unpin`, `drop` (a whole
  pin), `ipns`. An import keeps the list of new block IDs, not the bytes:
  those are read from the block store when it runs.
- **Order:** operations on one pin's blocks run one at a time, in order.
  Four pins are worked on at once, so one that hangs holds up only itself.
  An IPNS put waits for the imports queued before it, but nothing waits for
  it: on the public network it can take a minute. Several puts for one
  pin become one, of the current record.
- **Every operation looks at the index when it runs** and does what is right
  by then: it does not pin what was removed meanwhile, nor unpin what
  another pin still uses. So each one can be repeated from its start, and
  one cut short by a crash simply is.
- **Retries** wait 0.5 s after the first failure and twice as long after each
  more, up to a minute (ten for IPNS). When something fails, kunai asks Kubo
  whether it is there at all. While it is not, nothing is tried, and
  when it answers again everything is tried at once. Each retry also gets
  twice the time, since a call can be slow without being stuck.
- **One process works on the queue**, holding a lock on `kubo.lock` in the
  data directory. The commands `resync-kubo` and `collect` do the work
  themselves when no server runs, and otherwise wait for the server to.
- **What this costs:** for a moment after a publish (the measured times are
  in docs/performance.md) the content is served by kunai but not yet by the
  IPFS node. `/healthz` shows how many operations wait and how old the
  oldest is.
- `/healthz` still answers 503 while Kubo is down, as before, though kunai
  keeps working: the operator should know. A load balancer that acts on it
  would take a working instance out of service. Its own question to Kubo is limited
  to two seconds.
- The republish cycle does not go through the queue. It is a loop over the
  index that starts again by itself, so there is nothing to lose.
- Losing the index loses the queue with it. `resync-kubo` after `reindex`
  or `restore` makes Kubo right again.

### D123. An import trusts earlier pins until one fails
- **Replaced by D207.**
- An import sends only the blocks the pin did not hold before, because the
  pins of earlier versions keep the others in Kubo. That is wrong if someone
  else cleaned the node, its datastore was lost, or the earlier version is not in Kubo.
- Where the index shows it (a removed version still being released, a
  denied one), the import is marked `whole` and puts every block of its
  versions again. Otherwise the recursive pin notices: Kubo has to walk the
  tree to pin it. When a pin fails while Kubo is healthy, the next try is a `whole` one.
- An online Kubo does not fail on a missing child block. It searches
  the network for it, `offline=true` or not (tried on 0.41 with a node that had
  no peers), so that failure shows as a timeout.

### D124. Garbage collection instead of `block/rm`
- **Replaced by D207.**
- **Before:** kunai deleted every freed block from Kubo by CID. Kubo walks
  every pinned tree on the node for each one.
- **Now:** an unpin or a replaced record only removes the pin. Kubo's
  `repo/gc` deletes everything unpinned in one walk. It costs about as
  much as one `block/rm` of one block did (measured).
- **When:** once something was unpinned, a collection runs as soon as no
  work on blocks is waiting, but at least `KUNAI_KUBO_GC_MIN_GAP_SECS` (600)
  after the last one. Close to `KUNAI_KUBO_GC_CEILING_SECS` (3600) after the oldest
  removal it no longer waits for the queue to empty. "Close" is one minute
  plus twice the last collection's time, at most half the ceiling. A ceiling
  below twice the gap is refused at start.
- **Clock:** a removal's age counts from the request, not from the moment Kubo was told.
  It passes from the queue to the `meta` table in the transaction that ends
  the unpin, so it is always in one of the two.
- **Imports are safe from it.** Between putting a block and pinning its root
  nothing protects the block, and Kubo does accept `block/put` during a
  collection. So operations hold a lock for reading and a collection holds
  it for writing: it starts when none is half done, and none starts until it ends. An import
  that failed or was cut off by a crash starts again from its first block, so a
  collection in between costs only time.
- **The ceiling needs a Kubo that answers.** While it is down nothing can be
  deleted there. An operation that is still running (Kubo slow, but
  there) is waited for as well.
- **By hand:** `kunai-server collect` runs one now, whatever the gap, after
  the removals queued so far (waiting up to 30 s for them). `deny` prints this.
- Everything unpinned goes, also what others put on the same node without
  pinning it. The node is kunai's; it should not be shared.
- Kubo's own periodic collection (`--enable-gc`) must stay off, as it is in
  our Compose file. It knows nothing of the lock. If it does hit an
  import, D123 repairs it.

### D125. A denied block inside a repository
- **Replaced by D207.**
- Denying one block inside a repository stopped kunai from serving it, but Kubo
  kept it, because the repository's recursive pin did. This was so before and was
  found while testing deny.
- Kubo pins a tree whole or not at all. So the versions holding a denied block
  are unpinned in Kubo and listed in `kubo_withheld`. kunai still serves
  their other files. Later versions that still have the block are withheld as
  well when their import runs.
- `allow` clears the entries; `resync-kubo` then pins the versions again.

### D126. Staged totals are kept, not counted
- Every staging request added up all blocks the pin had staged, to check the
  plan's limits. Measured: 0.3 ms with nothing staged, 116 ms with 80,000
  blocks, on every request.
- The totals are now a row per pin in `staged_usage`, kept by SQLite triggers
  on the `staged` table, so no code path can forget to update them.

### D127. `git push` scans for secrets
- **Replaced in part by D152.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- A push to a public pin scans every new or changed text file of every
  pushed commit, before anything is sent, with the CLI's rules and scanner. It
  names the file, line, rule and commit, never the secret.
  `KUNAI_ALLOW_SECRETS=1` lets the push through and still prints the findings.
- Every commit counts, also when a later one in the same push removes the
  secret: each commit becomes a version that anyone can read.
- `--dry-run` refuses as well. A file whose content did not change is not
  scanned again when only its mode did.
- Commit messages, author lines, file names and symlink targets are not
  scanned. The CLI does not look at them either.

## Iteration 2, session 5: the web app

### D128. One package gives both tools
- **Replaced in part by D263.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Before:** `kunai` and `git-remote-kunai` were two packages, so two
  `cargo install` commands. The app and the README promise git clone lines,
  which fail without the second.
- **Now:** the helper is a second binary of `kunai-cli` (its code is
  `kunai_cli::remote_helper`). `cargo install` of that package puts both on the
  path. The other way round, a wrapper package depending on both, would have
  built the same binary names twice in one workspace.
- **The command** is `cargo install --git https://github.com/tpae/kunai kunai-cli --locked`.
  The crates are not on crates.io, so the canvas's `cargo install kunai-cli`
  would not work. `scripts/install-test.sh` takes the command out of the README, checks
  that the app shows the same one, and runs it against a clone.
- `KUNAI_INSTALL_COMMAND` changes what the app shows, for an instance that
  ships packages.

### D129. `/healthz` is about kunai, not Kubo
- **Replaced in part by D231.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- 200 while kunai can serve and accept writes. Kubo works behind the queue (D122), so
  a Kubo outage no longer makes the container unhealthy: restarting kunai
  would not bring Kubo back.
- `ok` keeps its meaning of "200". New: `status` (`ok`, `degraded`, `down`),
  `degraded` (a list) and `index`. The index is checked with a write that is
  rolled back, so a read-only or locked database is seen.
- A disk over the high-water mark is `degraded`, not `down`: existing pins
  still take new versions, and everything is served.

### D130. Plain modules, and what the canvas made unnecessary
- The app is ES modules served as written. CodeMirror is gone: the canvas's
  editor is a plain text area, and a keyboard user can Tab out of it.
- `syntect` is gone: the canvas colours code in weights and greys, which a
  small lexer in `kunai-render` does.
- Three WebAssembly modules, loaded when a page needs them, so that reading a
  public pin does not fetch the Markdown renderer or the `.gitignore` matcher.
- The development build optimises the hash and cipher crates. Without that the
  folder tests take minutes.

### D131. The app makes only `#k=` links
- **Replaced by D152.**
- `?k=` still works for curl and agents. Opened in the app, the key moves
  behind the `#` with `replaceState`, so it is not in later requests or in a
  copied address. The first request of such a link did carry it; that is the
  form's nature.

### D132. Errors are pages
- **Replaced in part by D157 and D358.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- For `Accept: text/html`, the same status codes with the canvas's words.
  Other clients get the text they always did.
- An old key on a pin whose link was replaced gets "This link was turned
  off". A pasted key that never fit says so and leaves the field open.

### D133. Alt+N, not ⌘N
- The canvas shows ⌘N for a new pin. Browsers do not let a page have it. Search
  is Ctrl+K or ⌘K as drawn.
- Pressing the theme switch back to what the system has returns to following
  the system.

### D134. The secret warning is for private pins too
- As in the canvas, and live while typing. A link can be passed on, and what
  was in a version stays until it is unpinned. "Pin anyway" goes on.
- Folders are scanned before the upload, file by file.

### D135. A paste too large for a text pin stays out of the editor
- 27 MB in a text area stopped Chromium for 8 to 20 seconds. Text over 1 MiB is
  held beside the editor and offered as a file; over the plan it is refused.

### D136. The folder chooser leaves out more than the CLI
- **Replaced in part by D159.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- The canvas leaves `.env`, `.DS_Store`, dependencies and build output
  unticked. `kunai publish` leaves out only what `.gitignore` names and
  `.git`. So the same folder gives the same root tree when the same files are
  chosen, not by default in both when such files are there. The test does
  both: with nothing to leave out, and with everything ticked back in.
- `.git` is shown, but cannot be ticked: the CLI has no way to pin it either.
- Symlinks: Chromium's folder picker leaves them out and does not say so.
  Seen in a test: with a link `dl -> d` beside a real folder `d`, it left out
  the files of `d` as well. The page cannot tell. `kunai publish` handles both.
- Changing the CLI's default would change what existing users publish, so it
  was left.

### D137. A folder is sealed in a worker, a few MiB at a time
- On the page's own thread, sealing made Cancel take 8 seconds. In a worker it
  takes effect at once.
- Two streams of 6 MiB at a time. Buffers are given back as soon as they are
  used; waiting for the browser to collect them made memory drift up with the
  folder. `tests/browser/s5-memory.cjs` compares 24 MiB with 96 MiB in a
  browser with no debugger attached, because a debugger keeps the bodies.
- A 429 is waited out and said so. Text pins wait up to 10 seconds, folders as
  long as the server asks.
- An upload that was cancelled is not resumed where it stopped. Pressing the
  button again starts over; blocks already staged are not kept in Kubo.

### D138. "Turn off" is a revoke
- **Replaced by D152.**
- There is no other way to turn a link off in v1: a new link key, which this
  browser then does not show. The owner can make a new link at any time.

### D139. What the lists say
- **Replaced in part by D176.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- "+a −b" beside versions and "vN" beside files are worked out in the browser
  from stored versions, for single files and over at most 20 versions. The
  server does no extra work for them.
- "Free, 12%" is stored bytes over `live_bytes_per_account`, counting the
  account and pins of this key not linked to it.
- `/pins` asks the server about the listed pins at most every five minutes.

### D140. Official pins come from a file
- **Replaced in part by D167.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- `KUNAI_OFFICIAL` is a TOML file and not a signed list: whoever can write it
  can already replace the server. The pins are signed; the badge is the
  operator's word.
- The operator's key is the CLI's. `scripts/official-pins.sh` runs wherever
  that key is and never on the server.
- Without the setting, `/welcome`, `/cli` and `/about` show the text built into
  the server, with no badge.
- The canvas's "[WHO MAKES KUNAI, AND WHERE]" is left out of About. Nobody has
  said what belongs there.

### D141. Contrast
- Two of the canvas's greys are under 4.5 to 1 on their backgrounds (`#5e5e5e`
  in both themes, `#8f8f8f` as mapped in light) and were moved just far enough.

### D142. Browser tests run side by side
- `scripts/browser-test.sh` gives each test its own server and runs three at a
  time. The per-address write limit is raised there, since every person in the
  tests has the same address; the 429 behaviour has its own tests.

## Session 6: one kind of pin, one kind of link

Protocol 2 is described in SPEC.md, which was written before the code. These
are the choices behind it.

### D143. A new protocol, not a new version of the old one
- **Replaced in part by D268 and D375.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Every string that derives, signs or binds starts with `kunai/v2/`, the pin
  key's included. One seed therefore has different pin IDs in the two
  protocols, and nothing of protocol 1 can be extended or misread by accident.
- `schema` is 2 and is looked at before a record is parsed, so an old record
  gets "made by an older kunai" and not a CBOR error. An old index and an old
  block store are refused by name; there is no migration.
- The seed's text form and the passkey keychain did not change, so neither did
  their format strings.

### D144. A key per path, derived downwards
- A child's key is HKDF(directory's key, epoch and name). A directory's key
  needs nothing stored to open what is below it, and one-way derivation means
  it says nothing about what is above or beside.
- The alternative, a random key per node kept in the parent's entry, would let
  a rename keep its blocks. It would also need the old tree to rebuild the
  same block, and the browser and the CLI would no longer make the same tree
  for the same folder. That parity is a requirement, so names it is.
- Cost: equal files at two paths of one pin no longer share a block. Measured
  in docs/performance.md.
- Title and commit are sealed under a third key that only the root key gives,
  so a link to one path does not read the commit message.

### D145. Tags prove a subtree belongs
- A holder of one path's key must check it from the pin ID down with no other
  key. Hashes give the chain, but the holder has to know which link to follow
  at each level, and the names are sealed. So each link has an 8-byte tag from
  the child's key, in the clear, and a share link carries the tags of its path.
- A position would not do: it moves when a sibling is added, and a link follows
  the latest version.
- What tags give away: that the entry at one place in version 3 is the same
  path as one in version 2 although its contents changed. Most of that was
  visible from unchanged links. Written in SPEC.md under "What ciphertext
  shows".
- A reader with the directory's key checks every tag, so a wrong tag is a
  broken tree and not a hidden trap for a link's holder.

### D146. A single-file pin is sealed as a file
- Same key, same associated data and the deterministic nonce of a repository's
  file, so there is one way to seal content. The version number left the
  associated data; the signed record already says which block belongs to it.

### D147. The path of a grant is sealed
- The instructions list the path among the grant's fields, and also say that
  file names never appear outside sealed data. The second rule wins: the path
  is sealed for the owner, and the reader's part holds only the last name.
  The server needs neither to serve the link: it follows the route.
- Sealed parts are padded to 512 bytes, so their length is no hint.

### D148. What a revoke needs to survive
- "As if it never existed" and "a signed creating request" are in tension: a
  copy of the request, sent again within its five minutes, would bring the
  grant back. A revoked lookup ID is kept until the request is too old. It is
  a hash that opens nothing.
- `secure_delete` is on, so a deleted wrapped key is overwritten in the
  database file.

### D149. The owner's client does not keep tokens
- A lost link cannot be shown again; the owner makes another. Keeping it,
  sealed, on the server would make "copy again" possible but would put every
  token on the server's disk under one key.

### D150. Findings travel sealed in the version
- The warning at link time needs to know about the scan at pin time, perhaps
  on another device. The version record carries a sealed, padded note for the
  owner. Findings stay in later versions, since a link to the pin also shows
  older ones.

### D151. The owner reads without a link
- The app opens the owner's pins from ciphertext with the seed. The page the
  server sends for `/p/<pin>` is the same bytes for every ID, existing or not,
  and a folder inside a pin sits behind the `#`, so names stay in the browser.
- `/api/v1/pins`, `blocks`, `ipns` and `car` still answer to anyone with the
  ID. They hold what IPFS holds. Hiding them would hide nothing.

### D152. Things that went with public pins
- Short aliases, `KUNAI_PUBLIC`, `KUNAI_PRIVATE`, `KUNAI_LINK_KEY`, compressed
  streams, the server's checks of names and git IDs, wrapped keys in the head,
  and the revoke operation. A share link already is a short address.
- `git push` no longer refuses a commit with a secret in it: nobody else can
  open the pin. It warns, and making a link asks.

### D153. Re-keying is described, not built
- **Replaced by D172.**
- See SPEC.md. Epochs are in every entry and all builders carry them over, so
  a client that raises one can come later without a new format.

### D154. The access log has patterns, not paths
- The rule was "not the path of a link request". A test that searches the log
  for tokens found one anyway: a link pasted after `/api/v1/blocks/`. A list of
  routes whose path may hold a secret is always one route short, so no path is
  logged.
- The same test at `RUST_LOG=debug` found decrypted text: the HTML sanitiser
  logs what it parses. Libraries are capped at `info` in the server binary,
  whatever `RUST_LOG` says.

### D155. A restored backup has no share links
- A backup may be older than a revoke. Restoring its grants would turn links
  back on that their owners turned off, without a trace. `restore` drops them;
  `--keep-grants` is for moving a box.
- Losing the index loses the links too. `reindex` rebuilds pins from blocks,
  and a grant is not a block.

### D156. A following link shows the newest version that remains
- An owner who removes the latest version means it, and the pin goes on. So a
  link that follows the pin steps back rather than dying. A link to one version
  dies with it.

### D157. Every dead link costs the same
- **Replaced in part by D348 and D358.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Unknown, expired, revoked and malformed tokens get one answer, one status and
  one count in the miss budget. Only the budget (429) tells more, and it says
  the same for a live link from that address.

### D158. No compressed upload streams
- Blocks are ciphertext, so `Content-Encoding: zstd` on `/api/v1/stage/car`
  saved nothing and needed a guard against bodies that expand. It is refused.

### D159. One set of rules for what a folder leaves out
- The chooser's rules moved from `kunai-pick-wasm` into `kunai-core::pick`,
  and the CLI walks a folder with them. The browser and `kunai publish` give
  the same folder the same git tree, by default and with everything included
  (`tests/browser/s5-folder.cjs`).
- The CLI says how many files it left out and why. `--include-all` takes them;
  `--no-ignore` only ignores `.gitignore`. `.git` is never taken.

### D160. A backup of another protocol is refused before anything is replaced
- `restore --force` moved the good index away and then found the backup
  unreadable. The backup is now opened and checked first.
  Test: `a_backup_that_cannot_be_read_replaces_nothing`.

### D161. A pin's own address is one page for everybody
- The server answers `/p/…` with the same 403 page whatever follows, and does
  not look the pin up. The page holds a blank owner's view; the owner's
  browser finds the pin among its keys and fills it from ciphertext.
- The path in a folder is after `#` there (`/p/<pin>#/src/main.rs`), because a
  path in the address would send a file name to the server.

### D162. No link before the button, and the link is there at the press
- Browsers allow a copy only while a press still counts, so the version is
  opened before the button is pressed, the token is made at the press, and the
  copy starts then. The link is shown only when the server has the grant.
- Before session 6 the link was copied while the pin was still uploading. That
  link opened the pin for ever; now nothing exists until it is asked for.

### D163. A link is shown once
- The server never has the token and the browser does not keep it. The panel
  names links by label, or by the start of the grant's ID. To send a link
  again, make another: a stored list of tokens would be a list of live keys.

### D164. A link made on an old version's page shows that version only
- "What you see is what you share". The form says so. Everywhere else a link
  follows the latest version.

### D165. The secret warning counts older versions
- A link that follows the pin opens its history, so a key removed in version 2
  is still reachable. The warning names the version. For a link to one path,
  only findings under it count.

### D166. Lists in the browser have new names
- **Replaced by D174.**
- `pins-2` and `next-2`. A browser that used protocol 1 keeps its seed, but
  that list names pins the new derivation cannot open. It is left alone, not
  misread.

### D167. Official pins are read by their link
- `/welcome`, `/cli` and `/about` lead to the link in the operator's file, and
  only while it works; otherwise to the guide built into the server. The badge
  goes to the pin the file names, by whatever link it is opened.

### D168. The tests look for tokens, and into uploads
- Every request of every browser test is searched for every token seen in that
  test, as text and as bytes, in the address, headers and body. The link's own
  address is the one exception.
- Folder uploads are sent as Blobs, which Playwright does not record, so until
  now no test had looked inside them. `lib.cjs` hands each one over first.

### D169. The secret scan names share links
- Whoever reads a pin that holds a share link can open the pin behind it, so
  the scan warns, as it did for links with a key. Links with `?k=` open
  nothing any more and are no longer named.

### D170. A push and an update read each block of the old version once
- The keys of new files come from the directories above them, so those
  directories are read before they are rebuilt. The first version asked the
  instance twice, which made a push of ten files 59 requests, against 37 before
  a key per folder. Blocks read are now kept until the push ends. The record,
  the body and the root are still read again after git's listing: the push must
  see what the pin is at that moment, or whether a version was removed.
- `kunai share` takes `--accept-rollback`, as its own error message says.

### D171. Links made in one second are listed in the order they were made
- The list was sorted by the second and then by the grant's ID, which is random, so
  the newest link could be under older ones. The order of the rows decides now.

## Iteration 2, session 7: the account pin

### D172. A re-key ends links first and publishes last
- Order: stage the resealed blocks, revoke the grants at or below the path,
  publish. Publishing first would leave a moment, and after a crash a state, in
  which the owner's list shows links as live that open old versions only.
- The price is a state in which links have ended and the re-key has not
  happened. It is the safe one of the two, and running the command again
  finishes. The CLI and the app say so when the publish fails.

### D173. The owner's note remembers the epochs of re-keyed paths
- **Replaced in part by D272.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Found while writing the design: an epoch lives in the entry, so deleting a
  re-keyed path and making it again started at epoch 0, where the locked-out
  key works. A version whose predecessor was unpinned has the same gap, since
  the old tree is not there to read epochs from.
- The alternative was to start every new path at the number of its version.
  That needs no memory, but every link to a file that is deleted and comes back
  would end, re-keyed or not.
- `rekeyed` is absent while empty, so notes and vectors of pins that were never
  re-keyed do not change, and no schema number does.

### D174. The account pin is an ordinary pin at a reserved number
- `4294967295 - generation`. It could have had a derivation string of its own;
  a number needs no second path through signing, staging, sharing or verifying,
  and the browser's 32-bit indices hold it.
- It is not the account key. An account key is what claims name, so a pin with
  that ID would tell the instance whose account pin it is.

### D175. The passkey's keychain no longer counts pins
- It was written once, when the passkey was made, and its count was wrong from
  the next pin on. Keeping it right would take a passkey prompt per pin. Two
  counts can disagree, one cannot: the keychain is `{schema: 3, seed}` and the
  account pin alone says how many pins there are.

### D176. An index file's name says when it last changed
- The panel wants the newest pins first without reading every file, and one
  change should rewrite one file. A separate list of recent pins would be a
  second file to rewrite and to disagree. With the time of the newest change
  and the number of live pins in the (sealed) name, the directory answers both.

### D177. The account pin's history is bounded by starting over
- A removed version leaves its signed record, about 1 kB, for good, and an
  instance allows 10,000 versions per pin. One write per change would reach
  that at the size this session is meant for. So after 4,000 versions the
  client moves to the next generation. "Removed" (410) is what sends a client
  onward, so there is no pointer to keep and nothing to look up.

### D178. The account pin is left out of the plan's figure by the clients
- **Replaced in part by D247.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- The task asks that its storage does not count, and that the instance cannot
  tell it from another pin. Both hold only if the instance is not asked: it is
  never claimed, so it is in no account's total, and the clients leave it out
  of what they show and keep it under 16 MiB themselves. An instance's limits
  for unlinked pins hold for it as for any other.

### D179. The browser re-keys a folder piece by piece
- Reading a folder whole and sealing it again would need its size in the page
  twice. Which blocks are folders and which are pieces of files is in the
  clear, so the page fetches the folders, makes a list of pieces with both of
  their keys, and then opens, seals and lets go of each piece as it comes. It
  gives the same blocks as the CLI (`same_as_the_cli` in `kunai-wasm`).
- Streams go up one after another, at most 4 MiB each. The page says how many
  pieces are sealed; it reloads when the version is out, since everything on
  it was opened with the old key.

### D180. A push on top of a removed re-key starts from the files
- **Replaced by D272.**
- After the latest version is removed, a push normally builds on the newest
  one left, to reuse its blocks. When the removed one had re-keyed something,
  the tree before it is under keys that were locked out, so the push seals
  everything again. It costs an upload; the other way would undo the re-key
  without a word.

### D181. Favorites carry a copy of the row
- The design had favorites as numbers, with the panel reading the files that
  hold them. Twenty favorites can be in twenty files. A copy of the row makes
  "favorites load first" one read, and costs a second small file when a
  starred pin changes. The limit went from 1,000 to 500 to keep it small.

### D182. The CLI notes which pins changed, not what changed
- `kunai pins`, `publish`, `update`, `rekey`, `unpin` and `git push` note the
  pin's number in `account-<key>-<instance>.json` and then describe the pin
  from its newest signed record. That is a few more reads than keeping the
  row, and it cannot be wrong: a note that is written twice, late or by two
  commands at once gives the same row. The browser has the row at hand while
  it publishes and keeps the operation instead.

### D183. The account pin is written without patience
- The CLI waits up to 15 minutes for a server that says "slow down", which is
  right for the thing asked for and wrong for the list that follows. The list
  gets no waiting, a line on stderr, and another try with the next command.
  Many publishes in a row therefore write the list in fewer, larger steps.

### D184. Twice the writes for one address
- A change to a pin is now followed by a stage, a publish and an unpin of an
  old version, all from the same address. The default limit for one address
  went from 30 to 60 writes a minute. The limits for one pin and for bytes
  did not change.

### D185. An update without a title keeps the title
- `kunai update` of a folder dropped the pin's title when `--title` was not
  given, though a text kept it. With names in a list that shows. Both keep it.

### D186. A key is only scanned for when it may have pins
- A key made on this device and never seen with an account pin has no pins,
  so nothing is looked up for it. A key that came from elsewhere, or one whose
  account pin is gone, is scanned. The scan shows an instance every pin of a
  seed in one run, which is what the account pin is there to avoid.

### D187. The new pin's number comes from the list
- A machine new to a key counted up from pin 0, one request each, and the CLI
  gave up after 64. It now asks the account pin when the first number it tries
  is used. Numbers are never skipped, since a scan stops at a gap of 20.

### D188. The scripts go out without function names
- The WebAssembly modules carried the names of their functions, over a third
  of their size, which nothing reads. `scripts/build-web.sh` now leaves them
  out: 2.2 MB became 1.5 MB with the account pin added.

### D189. A saved link is only found to have ended when it is opened
- Asking after every saved link when the panel opens would tell an instance
  which links one person keeps, and spend each link's first-use window. The
  page of a link that was turned off knows its own address, so it marks the
  entry. Pages for other failures look alike and do not (`s7-panel`).

### D190. The list is read before the first letter of a search
- Reading more files while someone types would let the requests follow the
  words. The search field reads the rest of the list when it gets the focus.
  At 10,000 pins that is 1.3 MB and about half a second on localhost, once.

### D191. Saving a link uses the star's place
- The canvas has no board for favorites or saved links. A pin's header has
  one star: for its owner it is the favorite, for a reader it keeps the link.
  They are never both there, since an owner sees their pin at its own address.

### D192. The measurements use real pins
- `scripts/many-pins.sh` publishes 10,000 signed and encrypted pins and finds
  them by the scan, instead of writing 10,000 rows. The first shape of the
  list is the kind one (numbers and times in the same order), so it measures
  again after 200 old pins changed, which spreads the newest rows over most
  files.

### D193. The sidebars leave the canvas
- **Replaced in part by D353.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- On the canvas the sidebar starts narrow, and its Search and Pins icons only
  widen it; the strip on the right has two buttons for the one details panel.
  Buttons that look different did the same thing.
- Now each does what it shows: Search opens a box over the page, Pins is
  `/pins`, and the theme, CLI, About and source are in the account's menu. The
  sidebar starts open on a wide screen. The strip on the right is gone, and the
  button in the bar says "Details".
- Favorites, saved links and the long list are in the sidebar as before, but it
  has no field of its own: the box searches, and reads all of the list before
  the first letter (D190).
- `docs/design` still shows the canvas as it was drawn.

### D194. One content width
- The canvas has six: 680 px of text, 796 for folders and the editor, 896 for
  data and HTML, 620 for the account, and the whole window for code and pins.
  Going from one pin to the next moved everything. All pages now have 796 px,
  and code has the box that HTML has. Notices and sign-in stay centred, and the
  phone is as it was.

## Session 8: one block store

Numbers start at D200: D193 and D194 were taken by the branch
`claude/local-ui-and-setup`, which was merged after session 9.

### D200. The store's object names are the gateway's paths
- **Replaced in part by D315.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- Blocks are `ipfs/<cid>` and IPNS records `ipns/<pin id>`, with the content
  type, caching and disposition stored on each object. A CDN or the store's own
  address then answers what an IPFS client asks, with no rewriting. The probe
  block `ipfs/bafkqaaa` is stored as an empty object, because
  a store does not know that an identity CID needs none.
- A plain store cannot tell staged blocks from published ones, so a staged
  block can be read from a public store address by someone who knows its CID,
  until its publish or its expiry (a day). It is ciphertext, uploaded under the
  same limits. The server's own address still refuses it.

### D201. Kubo announces; it speaks no Bitswap
- **Replaced in part by D275.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- What was found, and what was ruled out, is in SPEC.md, "Finding a pin on the
  IPFS network". The version record, head record and root tree are the three
  blocks Kubo keeps per version.
- With Bitswap on, a client that is already connected to kunai's node asks it
  over Bitswap and never tries the block address (seen with Kubo 0.43.2). So
  both `Bitswap.ServerEnabled` and `Bitswap.Libp2pEnabled` are off.

### D202. Tests on a nearly full disk
- `Config::for_tests` had the high-water mark at 90%, so every test that makes a
  pin fails on a developer's machine that is fuller. It now takes
  `KUNAI_DISK_HIGH_WATER_PCT`, as the server does. The default did not change.
- Portability fixes for scripts and one test on macOS come unchanged from
  `claude/local-ui-and-setup`.

### D203: `/ipns/` may be cached for the record's own TTL

The gateway specification derives `Cache-Control` from the TTL inside the
record, and the conformance suite checks it. kunai's records say 5 minutes, so
`/ipns/<pin>` and the store's object do too. Clients of kunai do not use it to
find the newest version: they ask `/api/v1/ipns/<pin>` (5 seconds), and a
publish purges both.

### D204: a takedown always deletes, and says so if it could not

`KUNAI_DENY_PURGE` is gone. A store with a public address knows no denylist, so
a denied block that stays in it stays readable. `deny` deletes the blocks no
other pin uses and exits 1 if the store failed to. `allow` cannot bring them
back. `reindex` used to give up on the first missing record; it now keeps what
is newer than the missing record, and every other pin.

### D205: a freed block stays queued until the store has deleted it

Before, a failed delete was logged and forgotten: harmless while the server
refused the block. Now the row stays and the deletion is tried again.

### D206: conformance tests run on a real server with foreign blocks put in by hand

The suite's fixtures are UnixFS blocks and other people's records. The server
does not accept such a publish, and it should not learn to for a test. An
example program puts them into the store and the index and then runs the
ordinary router.

### D207: Kubo holds records and root trees; the machinery for content is gone

Removed, because nothing is left for it to do: recursive pins and moving them
with `pin/update`, garbage collections with their gap and ceiling,
`kunai-server collect`, `restore-store` (Kubo was the second copy; a backup is
now the only one), `kubo_withheld` (a denied block no longer has to break a
recursive pin), and `kubo_gc` in `/healthz`. The queue stays: a write must not
wait for Kubo, and it carries records, roots and IPNS puts. A removal is
`pin/rm` and `block/rm` of the few blocks concerned.

### D208: the empty block `bafkqaaa` is in every store

IPFS nodes ask an HTTPS address for it before they use the address. The S3
store had it as an object; the local store did not, and a web server in front of
the directory was then ignored by both Kubo versions (found by
`scripts/stranger.sh`). Now both have it.

### D209: a provider with Bitswap turned off

Kubo's node announces an HTTPS address it does not serve itself, and speaks no
Bitswap. This is stock configuration, not a patch. See SPEC.md for what was
tried and what fails with Bitswap on.

### D210: which bytes the server still sends

The CLI and the app read the IPNS, head and version records, lists and grants
at the server; every encrypted block comes from the block address. The records
could come from there too. They stay at the server because they are small and it
gives them fresh, while a CDN may keep the older ones for a while.

### D211: reading ahead with a window

- **Replaced in part by D323.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
A file is fetched 16 blocks at a time, at most 48 MiB ahead of the reader, in
the order it is written. The window is what bounds the memory of `kunai get`,
`verify` and `git clone`, whatever the size of the file.

### D212: no second source for a bad block

A block that does not match its hash ends the read with an error that names the
address and the block. Asking the server for the same block would hide a store or a
CDN that is broken, and its operator is the one who has to know.

### D213: above KUNAI_LINK_MAX_BYTES, 413 and the command

The limit is there because one `curl` of a large link costs the server the
whole file in traffic and decryption. 413 has a plain-text body on every form
of the address, the bundle of a folder included. A `Range` request for such a
file is refused as well: otherwise the limit is one header away from nothing.
`kunai get --range` is the way to read a part.

### D214: the page names the block address

The app reads the account pin before the first answer of the API, so the
`Kunai-Blocks` header came too late for it. The page has the address in
`data-blocks`; the content policy of the same page allows exactly that origin.

### D215: a reader that meets a publish asks again

A publish replaces the head record and the old one is deleted. A reader that had
the older IPNS record then got a 404, and with two machines writing the account
pin at once one of them gave up (seen once in 20 runs with the S3 store, on the
code of session 7 too). `fetch::latest` and the app now ask for the IPNS record
again and go on only if it names another head; a head that is really missing is
still an error.

### D216: chunks are sealed twice, not kept

Sealing is deterministic, so the bytes of a chunk need not be kept between
computing its CID and sending it: the file is read again. The CID of the second
sealing is compared with the first, and a difference means that the file changed;
the upload stops and nothing is published. The alternatives were a copy of the
sealed file on disk, or sending chunks before the root is known, which would
send what the pin has already.

### D217: git blobs are spooled

`git cat-file` streams a blob, but only from its start and once, and four uploads
read four places at a time. A push therefore copies blobs over 256 KiB to one
unnamed file under `.git/objects`. It needs free disk space for the large files of
the push, and leaves nothing behind when it is killed.

### D218: re-keying reads a large file twice

The alternative was a temporary copy on disk. A re-key of a large path already
sends it whole; reading it twice costs time and needs no space.

### D219: one large or binary file is a folder pin

A text pin holds one block. A larger or binary file given to `kunai publish` was
refused; now it is a folder with one file, which every reader can open already.
`kunai update` with such a file replaces only a pin that holds just that file, so
that nobody replaces a folder with one file by mistake.

### D220: the server checks the exact shape of chunk lists

- **Replaced in part by D314.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
The shape follows from the size alone (`tree::chunk_span`, frozen since session 2).
The server accepts that one shape and no other, so a list that readers would refuse
is never published, and a size cannot be made up to pass a plan's limit.

### D221: crypto crates are optimised in test builds

The large-file tests took 108 s in a debug build, nearly all of it in
unoptimised cipher code. With `opt-level = 3` for those crates and `kunai-core` they
take 13 s. Checks for overflow and `debug_assert` stay on.

### D222: the declared size is a header, and not signed

`Kunai-Upload` saves everybody the bytes of an upload that cannot be published. It
gives no right: what it says can only get an upload refused. So it needs no
signature and no new record. What is really there is checked as it arrives and at
the publish. The chunks of a file are ciphertext, so only the publish, which reads
the chunk lists, can tell how large one file is; until then an untrue header costs
the instance at most one version's worth of storage for a day.

### D223: staged bytes count against what the pin may store

Staging was held to `bytes_per_version` only, so a full pin could keep another
version's bytes on the instance for a day, again and again. They now count
together with what the pin and its account store.

### D224: uploads share a fixed amount of memory

64 streams with 16 MiB each made 1 GiB. They now take their share from one pool of
192 MiB. A stream that finds it empty stores what it has gathered, gives its share
back and only then waits, so no stream waits while holding memory another needs.

### D225: an unpin deletes before it answers, for up to 20 seconds

It used to do 2,000 steps and leave the rest to the background. The server refuses such
blocks at once, but the store's own public address serves them until they are deleted. In the first
5 GiB run the answer came after 0.06 s and the last of 5,125 blocks went within 1.5 s. Now the
answer waits for the deletion. The limit keeps a request from running into its timeout when the store is slow.

### D226: `/api/v1/stats` counts bytes

The measurements of session 8 need what the server sends and receives. A body is wrapped only when
`KUNAI_STATS` is on, and keeps its length.

## Session 9

### D227: a child's peak memory is measured by a process that has none of its own

On Linux `ru_maxrss` of a child starts at the peak of the process that started
it: `exec` notes the memory of the image it replaces.
`crates/kunai-cli/tests/big.rs` therefore starts itself again as a small process
that starts the command and waits for it. The limit (160 MiB) is as it was. A
test of the measurement checks both directions, and making the CLI read a file
whole made the test fail (237 MiB).

### D228: tests that need the server's kill points are ignored, by name and with the reason, in a release build

The alternative, kill points in release builds, would put a way to end the
server into what operators run.

### D229: every wait for a 429 is announced, with the reason, its length and the time after which the client gives up

Waits of requests sent side by side are announced once. The limit stays per
request (`KUNAI_WAIT`, `KUNAI_PUSH_WAIT`, 900 s): a long push is paced on
purpose and must be able to take longer than any single wait. The error now says
"gave up after waiting".

### D230: CDN purges are rows in the index, one per URL and receiver, written with the change and deleted when the receiver has said yes

Failures back off to 5 minutes for the whole receiver; a request the receiver
refuses (a 4xx) is sent in halves, so that one bad URL is alone in failing. Rows
for blocks are written when the blocks leave the store; an unpin's other rows
are held for 45 seconds or until its blocks are gone, whichever is first, so
that a CDN in front of the store cannot fetch a block back. Rows for a receiver
that is no longer configured are dropped at start, with a log line.

### D231: the operator has a listen address of its own (`KUNAI_OPERATOR_BIND`), with no password, and no token on the public address

A token would be one more secret to leak and to compare, and would put an
operator's endpoint on the internet. The public `/healthz` says `up` and
`accepting_pins`, and its answer is kept for a second, because it costs a write
lock and a request to the store.

### D232: the index is migrated, one version at a time, each in one transaction with its version number

The schema of version 6 is frozen as the base; a new index goes through every
migration, so a new and an old one cannot differ. Versions before 6 are still
refused by name (D225 and the sessions before).


### D233: the committed WebAssembly is the same bytes on every machine

It was reproducible only where it had been built: panic messages held the home
directory of that machine, which was also published with every page.
`scripts/build-web.sh` now builds through a wrapper around rustc that rewrites the
cargo, Rust and repository directories. A wrapper and not `RUSTFLAGS`, in a target
directory of its own, because cargo does not see the change. `wasm-opt`, used if
it happened to be installed, is gone: it was not used for what was committed. Two
builds in different directories with different cargo homes gave the same bytes.
Another Rust version gives other bytes, so CI pins one.

### D234: CI runs the gates of `scripts/verify.sh`, one job each

A gate that fails in CI is then run by hand with the same words. `lint`, `deps`
and `debug` start at once; the release tests and every older gate wait for `lint`.
Every gate is a job of its own, so they build more than once but answer side by
side. Only GitHub's own actions are used.

### D235: an advisory is an error, also for an unmaintained crate; exceptions have a reason and a date

The policy is docs/dependencies.md. The one exception is `chrono`, which
`object_store` uses. `ammonia`, the HTML sanitizer, was upgraded for
RUSTSEC-2026-0716 (a `set` tag that gets through). kunai was not open to it as far
as its settings go, SVG is not allowed, and it was upgraded all the same.

### D236: rustfmt with lines of 160, and two clippy lints off

The code was written with long lines, and 160 changes least of it. `type_complexity`
and `large_enum_variant` are off for the workspace: they ask for names and boxes
that would help nobody here. Everything else is an error.

### D237: a tree may be 512 folders deep, and a folder's parts nest 16 levels

Reading recursed as deep as the data said, so a stranger's tree overflowed the stack
of whoever opened it, the server included. 512 is more than any path of 4,096 bytes
with useful names. A node key counts how often `child` led to it, which costs nothing
in the format; the server, which sees no names, walks iteratively and caps the number of
links one version may have.

### D238: a forwarding header is believed from a trusted proxy only, and none is trusted by default

`KUNAI_TRUSTED_PROXIES` lists them. `X-Forwarded-For` is read from its end, since a client
writes its beginning. Naming a header without a proxy stops the start: until now that
setting alone let every client choose its own address, and ignoring it would silently put
all clients of a proxy under one limit. `KUNAI_TRUST_CLOUDFLARE` stays, and now checks that
the peer is Cloudflare. The list of Cloudflare's networks is in the source and can grow old;
an operator can list networks instead.

### D239: what a request may cost is decided before its body is read

The address's rate limit is looked at first, and bodies share a budget of memory of which
one address gets a quarter. Refused with 429, not 503: the CLI waits for a 429. The rest of a
refused body is read and dropped in the background, within limits, because a client that is
still writing when the connection closes sees a broken pipe and never the reason.

### D240: HTTP/1.1 only, a quarter of the connections for one address, and streams that stand still end

HTTP/2 to the server was on by accident of a feature flag, with its own set of attacks and
no user: a proxy speaks 1.1 to it. A connection that moves less than 16 KiB in
`KUNAI_STREAM_IDLE_SECS` ends, in both directions. Answers to share links count as streams,
of which one address gets a quarter.

### D241: the operator's address answers no request whose host is a name with a dot

It has no password (D231). A web page in the operator's browser could reach it by a name
that resolves to 127.0.0.1; now it cannot. A panic anywhere is answered with 500 and logged as
a place in the source, without its message, which can hold what the request sent.

### D242: a claim works once

A claim sent again within five minutes undid an unclaim. Claims seen are kept in the index
until they are too old to be accepted. Other commands need no such list: repeating them
changes nothing.

### D243: the server does not compile with a panic in it

`unwrap`, `expect`, `panic!`, indexing and slicing are errors in `kunai-server`; the few
exceptions carry their reason. Arithmetic is not covered by the lint, 90 places of which
nearly all add up what the server itself counted: numbers from a stranger are held to
63 bits when they come in, and the fuzz targets run with overflow checks. `kunai-core` keeps
its indexing, under the fuzz targets, since its loops over blocks would not read better.

### D244: readers check a sealed block's nonce

XChaCha20-Poly1305 does not commit to its key. An owner who knows two keys can make one block
that opens to two texts, so two share links could have shown different contents under one
signed version, although kunai says a version cannot change. The nonce is already an HMAC of
key and text by the format; a reader now computes it again and refuses any other. No block
that kunai ever wrote is affected, and no format changes. It costs one HMAC-SHA256 over what is
read: opening 1 KiB went from 3.1 to 4.5 µs, 64 KiB from 71 to 157, 1 MiB from 1.6 to 2.5 ms.

### D245: names from a pin are written out for a terminal, not sent to it

A file name, title, label or an instance's message can hold escape sequences and marks that
reverse text. The CLI and the git helper print them escaped. `--json` and files are exact.

### D246: fuzzing with libFuzzer, behind the signatures, with the corpus in the repository

A target signs and seals its own input where the format is signed or sealed, otherwise the
fuzzer would only test that a bad signature is refused. `fuzz/` is a workspace of its own,
because it needs a nightly compiler; its targets are functions of a library, so a test on the
stable compiler replays the whole corpus.

### D247: a pin without an account has limits by address and a lifetime, and the account pin claims itself

A new key costs nothing, so no limit can be tied to it: the limits are by address, in memory,
and one total. Claiming each pin for a fresh account would pass by all of them, so new accounts
per address have a limit too. The lifetime counts from the last version, and for pins from before
from the day the instance got the limit. The first use of a share link ends it; the owner's own
reading does not, since the server cannot tell an owner from a stranger who knows a pin ID. The
account pin is never opened through a link and was never claimed, so every list of pins would have
been removed after 90 days. Claiming it for the account would tell the instance whose it is.
It is claimed for itself, within the present format: the instance learns that it is an account
pin and not whose, which its place in the traffic already told.

### D248: removals are logged in a table that refuses changes, and say who

An unpin, a removal by the operator, a denial and the end of a lifetime each write one row in
the same transaction as the removal. Triggers refuse to change or delete a row; an operator with a
shell can still drop the triggers, so this guards against mistakes and not against them. What the
instance removed answers 410 and says so, at the pin's address, a version's and a link's; what an owner
removed answers as before, as if it had never been. That a denied pin's links said nothing
was a choice of session 4; the tests for it are changed.

### D249: a report keeps the token of the link until it is closed

The operator has to see what is reported, and the server cannot open a pin. So the queue holds the
link, as asked, and is the one place on the server where a token rests. Closing a report erases it
(`secure_delete`, and the write-ahead log is emptied); backups leave the queue out. No address of
who reported is kept. A report has to name a link that works, so the queue cannot be filled with
nonsense, and holds 20 reports a link and 10,000 in all.

### D250: a blocked key keeps what it has

Blocking stops new versions, new links and claims. Taking down what is there is a decision of its
own, pin by pin, with a reason in the log. The owner can still unpin and turn off links.

### D251: stored data is migrated, by one process, and the store has a version

The index had numbered migrations since milestone 0. The block store now says its layout in
`meta/layout`; a store without it that is not empty is version 1, the one of the start of session 9.
Version 2 adds a marker for a pin that was removed as a whole, and who removed it: `reindex`
forgot both. A step writes nothing that doing it again would not write the same, and the number
changes last, so a cut is harmless. Data is migrated under the lock that a serving process holds:
a command of a new release beside the old server says to stop it. Layouts from before are
refused as they were. The fixture (`scripts/make-layout-fixture.sh`) was written by the
binaries of 6dd90df.

### D252: a write that has begun ends, whoever hangs up

A request that was dropped, by its client or by the time limit, was dropped wherever it stood: with
the store changed and the index not. Commits, unpins and stage batches now run in a task of
their own, which the request only waits for. A server that stops waits for these. The local store
now waits for the disk before a block counts as written (`KUNAI_STORE_FSYNC`), since the index,
which names it, was already durable. The order "store, then index" stays: a crash between them leaves a block
or a record too many, never one too few, and `fsck` finds it.

### D253: a backup is one unit, and its index goes last on both ways

Blocks first, the snapshot of the index last; restoring in the same order. Older snapshots are
kept with the blocks they name, 7 by default: without them a mistake is backed up over the only good copy,
and without an end to them removed content would stay for ever. Reports are cut out of the snapshot
since they hold tokens. When the store survived, `restore` prefers what it knows over the backup, because
a signed newer version is proof of itself, and a removal must not be undone. When it did not,
removals since the backup are undone, and nobody but the owner and the operator's own notes can say so;
the documentation does.

### D254: fsck repairs what follows from something else, and nothing more

Counts and sums follow from the versions; a block without a name follows from there being none; a
signed record in the store that the index does not have belongs to a publish that was never confirmed. A
missing block, a version chain that does not fit and a half-done removal are reported and left. It repairs
only with the server stopped, and looks beside a running one.

### D255: the Compose stack restarts kunai after Kubo, in order

kunai lives in Kubo's network namespace. `docker compose restart` stopped both at once; as long as
kunai ignored the signal and took 10 seconds to be killed, Kubo was back first. Now that it stops in
milliseconds it came back to a namespace that was gone, and stayed down. `depends_on: restart: true`
puts them in order.

### D256: load is measured by a tool that signs, at many clients at once, on the real binary

`kunai-load` prepares signed requests before it starts the clock, so that the client's own signing does
not hide the server's ceiling, and drives them at 1 to 256 clients. `kunai-synth` writes indexes with
millions of held blocks straight into SQLite: publishing them would take days and end in the same rows. What that
does not show is a store with as many objects. Client and server share the machine; the numbers are a floor.

### D257: one connection writes, several read

Every request took the one lock of the one connection, so a reader waited for a writer's `fsync`. SQLite in
WAL mode lets readers go on during a write. There are now one writing connection and 4 to 16
read-only ones, and statements are kept prepared. A log of 4,000 pages, not SQLite's
1,000, gave an eighth more publishes and grew the server's disk by 1.3% of a file of 1 GiB, over the 1% that
docs/performance.md promises; it was taken back. One
writer remains: that is SQLite, and it is the ceiling of this design (docs/scaling.md).

### D258: an unpin waits for its own blocks and for nobody else's

An unpin answers when its blocks are gone from the store (session 8). It got there by working through the
shared queue from the front, so with one large removal ahead every small one waited for it: 3.5 seconds at 256
clients. It now takes the entries of its own pin (migration 10 adds the index) and the background takes the rest.
That alone did not help a busy server: each unpin still held one lock through about seven turns at the writer. Releases
now need only the pin's lock, and the deletion is one pass for everybody who waits: whoever gets the lock next deletes for all,
and a ticket tells the others that a pass which began after theirs has ended.

### D259: a long history is read ahead

- **Replaced in part by D284.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
The git helper read one version after another, each a round trip. The list of versions that the
server gives without a proof is now a hint of what to fetch next, 8 and then 64 versions, 16 at a time. Nothing
is trusted: each version is still checked against the hash in the one after it. A wrong hint costs a fetch. No
shallow clone: a full one is linear, and 5,000 commits take 11 seconds plus the network. (Session 10: D284 reads further ahead, and there are shallow clones.)

### D260: the page starts without WebAssembly

The module is loaded when something first needs it. That is the only part of the page's memory that is
kunai's and not needed at once; the rest is Chromium's (docs/scaling.md). The editor needs it at once and gains nothing.

### D261: metrics have route patterns for labels, and the log has a JSON form

`/metrics` is at the operator's address, written by hand: it is text, and a library would bring its own server and
registry. No label comes from a request: a made-up method counts as `other`. Removals are counted from the log of
removals, not since the start. The log is text or JSON by setting; both say the same and neither has an
address. There is no setting to log addresses: an operator who must have them has a proxy.

### D262: `check` names everything at once, and `serve` refuses the same settings

A wrong setting is a line that starts with FAIL and the setting's name. What works and is seldom meant (no trusted
proxy, no purge, no operator address) is a note. `serve` refuses the wrong settings but does not wait for the store
or Kubo, since a restart after a power cut must not depend on what comes up first.

### D263: releases are static binaries, installed by a script that only checks for accidents

- **Replaced in part by D294.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
musl and zig give one file for every Linux and let one runner build both architectures. macOS needs a Mac. The
installer asks for no root, runs nothing until all of it has arrived, and compares a SHA-256 that comes from the
same place as the archive: it finds a broken download, not a taken-over repository. Signed releases need a key that somebody
keeps; that is the owner's to decide. The app's command is the script's address on the default branch, so it exists before the first
release does, and then names the way to build from source.

### D264: `kunai` ends quietly when its reader has gone

`kunai links | head -1` could end in a panic message: Rust ignores SIGPIPE, and printing to a closed pipe then
panics. The command now takes the signal as other commands do. `git-remote-kunai` does not: it writes to git
processes of its own, and has to be able to say what went wrong. Two scripts piped the CLI into `grep -q`, which
leaves at its first match, and so failed now and then; they read the whole answer first.

### D265: tests look for a free port by connecting, not by listening

A listener that a test opens to see whether a port is free is inherited, until `exec`, by a process that another
thread starts at that moment. The test then connected to it, took it for its own server, and found nobody there a
moment later (seen once). With three threads starting processes, 792 of 490,505
ports had such a listener; found by connecting, none of 315,208. A test that fails now prints what its server wrote.

## Session 10: a pin is a whole git repository

### D266: re-key's memory is checked by growth, not by the limit of the other commands

- **Replaced in part by D287.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
Re-key reads old blocks ahead and sends new ones at the same time, so it holds two
windows. Its peak depended on the machine (119 to 168 MiB) and stood against the
160 MiB that hold for the others. The check now re-keys a file of 192 MiB and one of
576 MiB: the second may take at most 48 MiB more than the first, and less than half its own
size. Measured: 120 to 127 and 130 to 134 MiB, on 2 and on 8 cores. With a re-key made to keep every
block the test fails (419 and 866 MiB). The alternative, one window for both directions, would have
made re-key slower to please a test.

### D267: names live in the head record, inline

The names are sealed in the head record itself, not in a block it links to. A move of a name then writes one block and needs no new
kind of block to stage, count, free or announce. The price is a cap (1 MiB) and that a push rewrites all names. Tag objects are kept raw in the
entry, so signed tags keep their IDs.

### D268: a keyed handle for each name

Somebody with the key of one folder has to find what their link follows, checked against the pin's signature, without the names key. So
`refs` is in the clear with a handle for each name, derived from the root key, and the grant carries one handle. The server learns that two heads have
the same name, which it could mostly infer from the versions. A separate signed record for each name was the alternative: more signatures, more blocks, and
no single point where two writers meet.

### D269: `replaces` makes writers take turns

A `seq` that only has to be higher does not notice a writer who has not seen the last head. `replaces` names it. A strict `seq + 1` would do, but
a client that comes back after a restore must be able to jump ahead.

### D270: numbers are signed, and a push that lost a race signs again

The instance could have handed out the numbers. Then an address with a number would name whatever the instance says. They stay in the signed record, and
a push that comes second gives its versions new numbers and signs them again: 5,000 signatures take well under a second, and no block is built or sent again.

### D271: `kept`, so that nothing depends on the index

A version that no name reaches must stay, also when the index is lost. The signed head lists the tips of those. The same list carries an import
that is not finished, so a cut push goes on from it, and no branch ever points at half a history.

### D272: re-keyed paths belong to the pin

If each branch had its own epochs, the old key would open new versions on every other branch. One list for the pin, honoured by every builder, closes that. Epochs below a
re-keyed path start again from 0, so that the same path has the same key on every branch, and a link keeps working after a merge.

### D273: a submodule's commit ID is sealed

The reserved form was an identity CID of the commit among the tree's links, which are in the clear. Git object IDs never appear there. It is a sealed block of 20 bytes.

### D274: a link shows one name

A link to the whole pin could offer every branch to `git clone`. It shows what it follows and nothing else, so that an owner who shares a pin does not share
their other branches by accident. The key in the link could open them; the spec says so.

### D275: only the tips are announced

Announcing every version of a history of 5,000 commits would cost a small instance hours of provider records for addresses nobody asks the network for.
The head record and the versions that names point at are announced, each with its root tree; the rest is asked of the same provider, which the walk has found
by then. What a name leaves behind is unannounced in the same transaction.

### D276: a version says what its parents' commits are when they are under an older key

A git commit's ID covers its parents' IDs. Somebody with a share link made after a re-key cannot open the versions before it, so they could not check the
first commit they can read, and `git clone` through such a link failed. `meta.git.parents` holds those IDs, only where a parent is under another
epoch. The clone is shallow there. What it shows beside the new content is the IDs of commits the reader cannot open, as any shallow clone does.

### D277: a branch is brought up to date before it is made the default or shared

After a re-key a branch that has not moved keeps a tip under the old keys. Git pushes build on a raised tree, but the default branch is also read with
the pin's current keys by share links and changed file by file by the app. So before a branch becomes the default, or a link follows it, its files are published once
more on it under the current keys, as the re-key itself does for the default branch.

### D278: the default branch of a new pin

`main` if it was pushed, else `master`, else what HEAD is in the repository it is pushed from, else the first branch. HEAD first was the other choice; it makes
whatever feature branch somebody was on the default of `git push --all`, and the default branch refuses forced pushes and deletion.

### D279: `kunai new` prints an address and takes nothing

`git push` to a new pin needs the pin's address first. A scan for a seed's pins stops at the first number that is not used, so a number cannot be
set aside for a repository that may never be pushed. `kunai new` prints the next one. If something else is published first, the pin is that, and the push
is refused as unrelated history; `kunai new` then prints another.

### D280: a number is looked for on every branch by the owner, behind the followed name by a link

An owner's `/v/<n>` finds version `n` from any tip the head record names or keeps. A share link's `/v/<n>` finds it only behind what the link
follows, in the server and in every client, so that a link to a branch does not become one to the others by counting.

### D281: a change is told against a version's parents

`history --path` and `diff` compared a version with the number before its own, which may now be on another branch. `diff` takes the first parent, as
`git show -m --first-parent` does. `history --path` says a merge changed a path only if it is as in none of the parents, as `git log <path>` does.

### D282: a share link never takes `--branch` or `--tag`

The person who opens a link holds one name at most. An option that could only be refused with "there is no such branch" would confirm to them which names do not exist,
so the CLI says that a link shows what it was made for.

### D283: two old git modes are kept as they are

The first public repository tried for the import, flask, was refused: five trees of its history have folders with the mode `040000`, a zero too many, as some old
tools wrote. git reads such trees, and servers take them, but the tree's ID covers the mode as written. Refusing them refuses the whole history, as nobody
rewrites a published one. A tree entry can now say `040000` or `100664` in a `mode` field, left out everywhere else, so that every other block has the
bytes it had. Names that kunai cannot keep (not UTF-8, equal but for case) are still refused: they could not be written to every reader's disk.

### D284: many versions of a history come in one stream

A clone of flask (5,607 commits) took 9.5 seconds, and git's own clone of a local bare repository 0.7. Most of the time went into one request per version, and into
blocks that two streams both brought, as each knew only one version before it: 301 MiB on the wire for 198 MiB stored. `POST /api/v1/car` takes many versions with all their
parents and sends each block once, 199.5 MiB. The client reads the records of a history the same way, begins the streams while it walks, and opens
directories and compresses files in parallel. The clone takes 4.2 to 5 seconds, six to seven times git's. The target was five times, and is missed.

What is left is work git does not do: opening and checking 26,600 blocks, compressing what kunai stores uncompressed, and git's own `index-pack` over the result, which alone takes
1.4 seconds. Two ways were looked at and not taken. Writing the pack's index ourselves would save that time and take away git's own check of what we give it. Running the
walk beside the writing was built, and hung on this repository: the writer waited for blocks of versions the walk had not handed over, and the walk for the writer.
It was taken out again.

### D285: names in the browser stay behind the `#`

The address of a file on a branch is `/p/<pin id>#@<name>/<path>`, of a comparison `#compare/@<name>/v<n>`. A browser sends nothing after the `#`, so the address can be kept, sent to
one's own other device or opened there, and the server sees a request for the pin. The device resolves the name from the head record that it opens with its own key. Whoever else
gets such an address sees that the pin is private, and the name, if the owner sent them the address: it is a link to send to oneself.

A name is one percent-encoded segment, so that `a/b` as a branch and `b` in the branch `a` differ. A tag is `@tags%2F…`, and a branch whose own name begins with
`tags/` or `heads/` is `@heads%2F…`. The switcher, the compare page and the choice of what a link follows are lists made from the opened record; no list is asked for.

### D286: a push reads near commits itself

`git push` asked git whether a move is a fast-forward, which commits are new, and whether a name still leads to what it left, each with a program of its own: 11 ms of a push that
takes 90. If every way back from the pushed commits comes to one known commit within 64 steps, reading them through the `cat-file` that is open anyway answers all three, and
exactly: everything found builds on that commit, so that commit reaches none of it. In every other case git is asked as before.

## Session 11: gaps that need no server and no change of format

### D287: freed blocks go back to the system

Re-key held no more than its 16 MiB budget, and still grew with the file: 130 MiB for 192 MiB, 139 for 576, and up to 176 by hand for 960. What grew was the allocator. glibc
serves a large block with `mmap` and gives it back on `free`, until the first such `free`: that raises its threshold to the block's size, and from then on every 1 MiB
block comes from the arena of the thread that asked. Work moves over many threads, each arena keeps what it had at its fullest, and the sum depends on which threads ran, so it differs by machine
and by run. `MALLOC_MMAP_THRESHOLD_=131072` made it flat at 91 MiB, which shows the cause.

The binaries now set that threshold themselves (`mallopt`, on glibc only), as their first act. After it: 89 MiB for 192 MiB and 90 MiB for 576. The cost is a system call and fresh pages for each
large block, which is small beside hashing and sealing it. A pool of buffers was the other way; it would have to be threaded through every caller, `reqwest` included, and the allocator does it already.

The test runs the child on two cores, whatever the machine has, as that is where it failed. It allows 24 MiB of growth and 124 MiB in all. With a re-key made to hold every block it
measures 404 and 861 MiB and fails.

### D288: how full a disk is, as df says it

The refusal at `KUNAI_DISK_HIGH_WATER_PCT` took used space as total minus what is available. Space that the process may never use, such as the blocks reserved for root or the rest of a container's
allowance, counted as taken, and a machine with 25 GB free was "90% full". It is now used / (used + available), which is what `df` prints and what can still change by writing.

### D289: a store that is gone is an error

A block that is not found is a 404 only in a store that is there. When something is not found, the server looks for the store's own mark, `meta/layout`, and answers 503 `store_unavailable` with
`Retry-After` when that is gone too; the operator's health and metrics count it. It costs one look at a file, or, in S3, one request in ten seconds, and only on a miss. Writes to a local
store look first, because the library makes the directories it needs: a publish while the disk is not mounted would begin a second store in the mount point. At start, an index that names blocks beside an empty store is refused, and `check` says so.

### D290: what kunai commits says that kunai did

After a re-key a branch gets one more version, with the same files under the new keys. Its author and committer were the pin's owner, and nobody was told: `git pull` brought a commit that nobody had made.
Now the author is `kunai (automatic) <PIN@kunai>`, the message says that kunai made it, that no file changed and why, and the CLI and the app say it when it happens. The fields were always
free text that the publisher seals; no format changes. Versions made before keep what they say.

### D291: verify all in one run, on a normal disk

The gate could not finish on the disk of the machine it was run on. Builds carry debug information that no test reads, and each gate left its temporary files to the next. The dev profile now keeps line tables only: backtraces still have
file and line, and a debugger shows no variables (`CARGO_PROFILE_DEV_DEBUG=2` brings them back). `verify.sh` gives every gate one directory for its temporary files, empties it after the gate, and removes builds that
only one gate uses. It refuses to start with too little disk and prints the most it took, so the number in scripts/README.md can be checked by every run.

### D292: a manifest that a release signs

The server sends the code that handles the seed, so whoever holds the server can take seeds. That cannot be prevented while the app is a web page. It can be made visible: `/static/manifest.txt` lists the version
and the SHA-256 of every file under `/static/`, the owner of the release key signs that text, and `kunai check-app` holds an instance to it. The build ID that the app shows is the hash of the manifest,
so one short number names all of it. The signature is embedded in the program: an operator cannot forget to deploy it, and one who builds from changed source has a manifest whose signature does not fit.

`check-app` looks at the pages too, since a page can load something the manifest does not name. It knows the exact script and style tags a release writes and the exact policy, and calls everything else wrong.
It ends with 1 for an unsigned build. What a page says in words is not checked: an operator's plans, guides and official pins are their own.

### D293: hashes on every load, and what enforces them

Script and style tags have `integrity`. Modules that modules import get theirs from an import map with an `integrity` table, which is the one inline block a page has; its own hash is in the policy, so no other can run.
WebAssembly is fetched with `integrity` read from that map, compiled once and handed over as a module. The folder worker, which is given the seed, was the gap: no browser checks what `new Worker(url)` loads.
The page now fetches its two scripts with `integrity`, and starts the worker from a `blob:` of exactly those bytes; the policy allows workers from `blob:` alone.

The instructions ask that the policy require the hashes. `require-sri-for` was removed from every browser. What ships in its place is the header `Integrity-Policy: blocked-destinations=(script)`, and that is sent. Browsers
without it still check every hash that is there.

A page that was open while the instance was upgraded may ask for a file of the older build and get the newer one, which its hash now refuses. It says so and asks for a reload.
Before, it ran a mix of two builds.

### D294: signatures by ssh-keygen

Releases are signed with `ssh-keygen -Y sign`, Ed25519, under the purpose `kunai-release`. Whoever uses git has `ssh-keygen` on every system the installer supports, the owner keeps one file with a passphrase, and
no service takes part. Looked at and not taken: Sigstore, whose identity would be GitHub's own, the party a signature is to be independent of; minisign, which nearly nobody has installed; GPG, for its weight.
The CLI checks the same format itself, about sixty lines over the Ed25519 check that records use, tested with signatures that `ssh-keygen` made.

CI cannot sign, so it leaves a draft. The signed list of sums begins with the version, or an old release could stand in for the one that was asked for. The source holds a placeholder, with which the installer installs nothing: an installer that
skips the check until there is a key would go on skipping it. No setting replaces the key; the test puts its own into a copy of the script.

### D295: Trusted Types

The app runs under `require-trusted-types-for 'script'` with one policy, `kunai`, in `ui.js`. It passes HTML from kunai-render only, at four places, and script addresses that begin with `blob:` only, for the folder worker.
Nothing changed in behaviour. Browsers without Trusted Types get the plain strings.

### D296: the seed in a browser is wrapped

IndexedDB held the seed as 32 bytes. It now holds it sealed with AES-GCM under a `CryptoKey` that WebCrypto made and will not export. A seed that is there in the old form is wrapped the next time it is read.
This stops who gets a copy of the storage without the browser's own key store: a synced profile, a backup, malware that greps files. **It does not stop** a script in the page, which can ask for the key to be used, or
somebody at the unlocked device. How well the browser guards the key on disk is the browser's matter: Chrome and Firefox keep it in the same profile directory, in another form, so a copy of the whole profile, opened in the same browser, still has both.

WebCrypto exists only on https and on localhost. On an instance at a plain `http://` address in a home network the seed stays raw, as before.

This is storage, not one of kunai's constructions: no record, key derivation or keychain changes, and nothing leaves the browser in this form.

### D297: the CLI's directory is the owner's alone

`~/.config/kunai` is made with mode 0700 and every file in it with 0600, from the first byte: opened with that mode, not changed after. Both programs put right what is there when they start, and follow no symbolic link.
Where `KUNAI_CONFIG_DIR` names another directory, which may hold other people's files or be somebody's home, only kunai's files are closed, and the directory itself only if it holds nothing else.
What cannot be changed is said and stops nothing.

### D298: headers

- HSTS for one year, without `includeSubDomains` or `preload`: those bind other hosts of the owner, which is the owner's to decide. Sent only when `KUNAI_PUBLIC_URL` is https.
- `Permissions-Policy` denies what the app does not use, and leaves out features that Chromium says it does not know, each of which is a warning in every visitor's console.
- `Cross-Origin-Resource-Policy` is `same-origin`, `cross-origin` at the block address (which is for anybody), and unset for `/s/`, whose files a person may embed.
- robots.txt disallows the addresses of pins, links, blocks, the API and reports. A link that a crawler finds elsewhere stays out of an index only as far as the crawler obeys; `noindex` was there before.
- A request's headers may take 16 KiB, else 431. hyper alone would close the connection above its buffer without an answer, so its buffer is larger and the limit is ours.

## Session 11, milestone B: losing a key

### D299: the recovery phrase

- **BIP 39's encoding and its English list, 24 words.** It is the list people and paper forms know, its words differ in four letters, and its test vectors check ours. Only the encoding is used: 256 bits of the seed and 8 of its hash. The PBKDF2 step
  of BIP 39 makes a wallet's seed *from* the words, which would be another secret; here the words *are* the seed. So nothing about kunai's keys changes, and a phrase can be written for every key there is.
- The check of 8 bits finds a wrong word or order in 255 of 256 cases. A word that is not on the list is named, with its place.
- Shown once means: gone from the page (and the terminal) before three words, at random places, are asked for. It can be started over, since the browser holds the seed anyway; a phrase that nobody wrote down is worse than one that was seen twice.
- `kunai key init` is now `kunai key new`, and the old name goes on working. Without a terminal nothing is asked, so scripts do not hang; `--phrase` asks on stdin all the same.
- `kunai key restore` reads stdin alone, so the words are in no list of processes and no shell history, and never replaces another key.
- **Not done:** the secret scanner does not know a phrase. A pasted key file is found by its prefix; 24 ordinary words have none, and looking up every word of every file would slow the scan. Whoever pins their phrase is not warned.

### D300: several passkeys

What there was: a passkey could be made while the account had none, and that was all. Two devices with the key could each make one, but nothing listed them, and none could be removed.

- **The instance keeps the list**, as a column beside each sealed keychain. The other place would have been the account pin, whose format would change. The price is named in the threat model: the instance learns which keychains belong to one account key. It knew the account key
  already (usage and claims are signed with it).
- To be tied to an account a passkey must be used: its own signature and the account's are both needed. So nobody can tie, and then delete, somebody else's passkey by knowing its ID. A passkey from before is tied at its next sign-in; until then the page shows it as one that cannot be removed yet.
- Removing deletes the keychain. It is for a lost device, and does not help against someone who used the passkey before and has the seed: the page says that. The last one asks twice, and the second question says what is left.
- One device makes one passkey for an account (`excludeCredentials`). A second in the same place would be no second way back.

### D301: "ways back"

The number is passkeys that the instance lists, plus a key file and a phrase *that this browser saw being kept*. Another browser cannot know of the paper, and the page says that only the person knows whether they still have it. The browser itself is not counted: it is what gets lost. With one or none there is a warning.

## Session 11, milestone C: losing the disk

### D302: a store that does not answer

- `object_store` tried ten times over three minutes, so every reader of a store that hangs waited for the request's own limit and the server filled with them. Now every operation ends within `KUNAI_STORE_TIMEOUT_SECS`, two attempts of half of it each, and after three failures in a row nothing is
  asked for until a look (once a second, by kunai itself and not by a reader) finds the store well. Three, so that one lost packet closes nothing.
- Reads and writes are judged apart. A store that is full refuses writes; readers should not notice.
- An answer that says no (not found, forbidden) is an answer. Only silence and errors of the store itself count.
- A body counts only when it came whole: a store whose headers come and whose bodies stop would look well otherwise.
- Local disk: no limit. See docs/durability.md.

### D303: Litestream

- **Replaced in part by D330.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- **Why it:** it is maintained (v0.5.21), Apache 2.0, one static binary, works on SQLite's log from outside the process, and speaks S3. LiteFS is a file system with a leader election for several nodes; rqlite and dqlite are other databases; a copy loop of our own (`backup` every few seconds) would read the whole index
  each time; the session API or the update hook would put replication into the write path, which this session must not touch.
- It runs from its image, pinned by digest, as the server's user, without capabilities, behind a compose profile.
- **What it cost:** it always holds a read of the index, so `wal_checkpoint(TRUNCATE)`, which a removal used to wipe the deleted grant from the log, waited its full 5 s with the only writing connection in hand: every unpin stood the whole instance still. Found by the drill. The server now waits a quarter of a second, and not at all
  after it was in vain once; the sweep tries again. The price: beside a replica, deleted rows stay in the log until it starts over. docs/self-hosting.md says so.
- `restore --replica` is the restore there was, with the index from a file and the blocks left where they are. Share links are kept, unlike after a backup: a day of revoked links that work again is a danger, half a second of them is a sentence in the runbook, and killing every link of an instance for it is not in proportion.
- **Not done:** revoking a link could leave a note in the store, as a removal does, and then even those seconds would be safe. That is a new kind of object in the store's layout.

### D304: the audit of writes

docs/durability.md has the table. Four flushes were missing (folders after a delete; restore; evidence copies; the CLI's replaced files). The test reads the order out of `strace`: killing the process, as `tests/data.rs` does, cannot show a missing flush, because the kernel still has the pages. A
simulated power cut (a scratch ext4 image that is shut down without its journal) was not run: this session's sandbox does not permit mounting one.

## Session 11, milestone D: knowing it works

### D305: the canary

- **A new key each run, in memory only.** A stored one would be a seed on the server, which nothing else here has, and would tie the runs together. The price is that a crash in the middle leaves a pin nobody can unpin; its ID is kept in the index until the run is over, and the next run removes it by that.
- **In process.** The requests go through the whole router, so through every check, limit and lock, but not through the listener, TLS or a proxy. Asking the public address from inside would test the host's hairpin routing as often as kunai. The block address is asked for over the network when it is one of its own, because that is the part an operator gets wrong.
- **No limit counts it:** its address is made up at each start in a range that no network carries, and that address and the pin of the run are let through by every bucket. Nobody can be taken for it, since the address of a request comes from its socket or a trusted proxy.
- It is not sent to Kubo: its record would stay in the DHT for two days. Its removal is not logged, because that log cannot be shortened and would grow by a hundred thousand lines a year.

### D306: the hourly sample

A cursor through the index and not a random draw: after n hours it has seen everything once, and what it found is looked at again until it is right, so the gauge goes down by itself after a repair. A block that is being removed is looked at twice, half a second apart. When the store does not answer, the run
ends and counts nothing: that is another alert. The size is asked for with one HEAD per block; one in 20 is read, which costs about as much as one reader.

### D307: proof of work

- SHA-256 because every client has it; a memory-hard function would be fairer to phones and would cost the server as much to check as the client to make, or a table of its own. It is a brake for an operator in trouble, not a wall, and the documentation says so.
- **Bound to the pin, for an hour.** One answer covers a folder's many streams. Bound to the address it would do for any number of pins; for a single request, an upload of 60 streams would take 60.
- **A new account needs it too.** Otherwise one free account per address is the way around.
- The challenge carries a mark only this process can make, so nothing is stored; a restart makes old ones void and the client is asked again. Clients refuse more than 26 bits, or an instance could burn their battery.
- It is a request header and an error, no record and no change of what a client without it sends: with the setting off, nothing differs. Pins without an account from older clients are refused while it is on, with a message that says why.

### D308: Litestream does not count its errors

With the bucket gone, `litestream_sync_error_count` stayed 0 and no error series appeared. `KunaiReplicaBehind` therefore compares what the index did (`litestream_txid`) with what was sent (`PUT` operations). An alert on the error counters would never have fired.

## Session 12, milestone 0: measuring with a network

### D309: a delay proxy, not traffic shaping

The kernel here has no `netem`. `kunai-far` is a TCP proxy that holds each chunk back for half the round trip in each direction, without a
limit on bandwidth, and charges one round trip for a new connection. It adds no loss and no jitter, so its numbers are a lower bound for a real network of that distance. One
stands between the clients and the server and one between the server and MinIO, so an upload that waits for the store pays both.

## Session 12, milestone A: compression

### D310: zstd at level 9, with a dictionary of our own

- **Replaced in part by D335.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
Measured on the whole history of flask (9,555 file blocks and 11,652 tree blocks), as stored bytes against git's own size: level 3 without a dictionary 6.54
times, level 9 6.25, level 15 6.14; level 9 with the dictionary 5.96. Before, 16.34. The target of 6 is therefore met only with the dictionary, and by little.

- **The dictionary** (`words/zstd-1.dict`, 16,787 bytes) is a text written by hand of what source files and folders have in common, and raw content, not a trained one: small files have nothing of their own to refer to.
  Phrases that occur in flask only were taken out again, since the measure would otherwise be of itself. It leans to Python and to Git's usual files; other languages gain less.
- **Level 9** compresses about 50 MB/s on one core here, and gives up on random data at over 1 GB/s. Level 15 saves 2% more and its time was not measured.
- **Each block starts from nothing**: a new context for every block. A context that was used before may find other matches, and then the bytes would depend on the order of the files.
- **Form in the label, not in a flag.** A flag in the entry would change the entries of unchanged files' folders; a byte before every text would change every incompressible block. With the label, a block that does not compress is the block it was.
- **The C library** (zstd-sys, version pinned with `=`), not a Rust port: the ports are decoders, or do not promise the same output from one version to the next. The price is a C compiler for the browser build too.

### D311: sizes that the server is told

The plan's limits count stored bytes, so compressed ones. The plaintext size would have to come from the client, which could say anything, and would tell the server how well each file compresses.
The upload's announcement (`Kunai-Upload`) carries stored bytes for the same reason. A chunk list had the file's size in the clear, which said no more than its chunks did; a piece list seals it.

### D312: trees are compressed too

They were 28 MB of flask's 208, much of it git IDs, which do not compress; names, modes and field names do. A folder is split by the size of its entries before compression, so that a file added
moves the same parts as before.

### D313: the switch is in the owner's note

It has to reach every device of the owner and must not show, so it is sealed with the note about names (`plain`, absent when false, so that notes of pins without it are the bytes they were). A reader without it, an older kunai, would ignore an unknown field
where it is allowed and refuse it where it is not: the note is read strictly, so an older client cannot write to such a pin. It cannot write to one with compressed blocks either.

## Session 12, milestone B: cutting

### D314: marks, ranks and distances

Considered and not built: a cut at the first candidate after a least size (as FastCDC does), whose sizes follow a curve that depends on how often candidates come. Taking the lowest rank in a window
lines up again after one or two pieces: in ten insertions of 1 KiB near the start of 64 MiB, one whole piece changed besides the last. The table alone would leak (review brief, section 9), hence the distance.

- **512 KiB to 1 MiB**, 768 KiB on average: a third more blocks than fixed pieces of 1 MiB. Smaller ones would line up sooner and cost a request and a row each.
- **1.5 s for 1 GiB** on one core; candidates are looked for in parallel, the choice is in order.
- **Re-keying keeps the cuts**, since a re-key reads and seals piece by piece without holding a file. The next change of such a file cuts it anew under the new key and uploads it whole, once.


## Session 12, milestone C: packs

### D315: small blocks share an object, and the index says where

Considered: larger blocks (tree nodes that hold small files) and packs. The first changes what a block is: a changed file would change its neighbours' block, which breaks "a file that did not change keeps its
blocks", and every reader would need it. Packs are invisible outside the store: hashes, records, answers and backups are what they were.

- **A block's row is what makes it be there.** That keeps the promise of an unpin with one commit: the address answers 410 at once, while the bytes wait in an object without an address. Before, the object itself had to go
  first, since the store's address served it.
- **64 KiB and 4 MiB.** 98% of the Go tree's 16,818 files make a block of at most 64 KiB, and a larger one gains little from sharing a request. A pack is what a rewrite reads and writes, and what one stream group brings.
- **Named before written.** Otherwise a kill after the PUT leaves an object nobody knows until somebody lists the bucket.
- **Rewritten after a minute, promised within an hour.** The minute gathers a wave of removals. The hour is for a store that was away; it is watched by a metric and an alert. A takedown sweeps before the command ends.
- **CARv1 as the format**, with nothing at the end or beside it: a pack can be read without the index, by any tool that reads CAR files.
- **Backups stay one object per block.** A backup outlives the store it came from, and `aws s3 sync` or `cp` of one must stay useful. It makes a backup into a bucket as slow as it was.

### D316: the store's own address, and who cuts out a packed block

With `KUNAI_BLOCK_URL` the store is read without the server. A packed block is not there, so the CDN has to ask the server for it, and the answer is cached like any block. An operator who has not changed the CDN must not find
small blocks missing after an upgrade, so `auto` does not pack there, and `check-block-url` tests a packed block. kunai's own clients ask the server for a small block that the address lacks, whatever the CDN does; a
large one they still never take from the server.

### D317: a damaged pack is not repaired by guessing

`fsck --repair` takes in packs that the index does not know, and forgets rows of packs that are gone: their blocks are then reported missing, which only a backup or the author's next upload cures. A pack that cannot be read
is left where it is and named each time.

### D318: the browser's module needs clang

zstd is C, and what it writes has to be the same bytes in the browser and in the CLI, so the browser runs the same C, compiled to WebAssembly with clang 18. Rust decoders exist; no other encoder
would write the same frames. `scripts/build-web.sh` refuses another major version, since the committed files must be reproducible. Building the server and the CLI needs only a C compiler, as SQLite did before.

## Session 12, milestone D: the write path

### D319: one flush for many commits

- **Replaced in part by D329.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
Every write went through one connection that held its lock while the disk flushed. Considered: a queue of jobs that one thread runs in one transaction (what docs/scaling.md had proposed), and splitting the commit from its flush.

- **Split.** `synchronous = NORMAL` makes a commit an append to the log. The guard that `Db::conn` returns waits for the flush when it is dropped, after it has given the connection back. All ninety places that write stay as
  they are, each with its own transaction and its own error, and none can forget to wait. One transaction for many jobs would have made one job's error the others', and needed all of them rewritten.
- **The first who waits flushes; those who come meanwhile share the next flush.** No timer: alone, a write takes what it took.
- **A failed flush ends the process.** After a failed `fsync` Linux may report success for the same lost pages. The next start reads what is there.
- **Readers can see a commit before its flush** (docs/durability.md). Hiding it would need the readers to wait as well.

### D320: small files of the local store in groups

- **Replaced in part by D328.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
A publish writes four files, and each was flushed with its folder on its own: on this disk about 1,100 to 2,800 files a second whatever the number of threads, measured beside other work, which is also about what 780 publishes a second need. The
database was half of the limit at most. One thread now writes all files that wait, asks the kernel to start writing them, flushes each one, renames them, and flushes the folder once: 15,000 to 27,000 a second in the same measurement.

Considered: `syncfs`, which is one call for all, but also waits for whatever else is being written to that disk; and blocks in the index or in packs, which a plain web server could no longer hand out. Files over 64 KiB go as before.

A pin's content, version and head are now written at once and not one after the other: nothing names them until the IPNS record does, which still comes after all three.

### D321: one emptying of the log for many removals

An unpin and a revocation empty SQLite's log before they answer, so that the deleted rows are gone from it. That is a checkpoint, a wait for readers, and it stops the writer. Whoever comes while one is under way now shares the next one, as with the flush.
Releases of one pin's blocks go in one commit instead of one each.

### D322: many blocks in one request

`POST /api/v1/blocks`, not a longer list of parallel requests: a browser opens six connections to a server that speaks HTTP/1.1, so 60 blocks take ten round trips. A `GET` with the hashes in its address would be cacheable by nobody in practice and end at the
limits of addresses. Only small answers (4 MiB), held in memory: the streams (`/api/v1/car`) stay the way to move much.

- **Where the instance names another block address, clients do not use it.** The operator put it there so that the server does not carry the reads, and the server would begin to learn which blocks are read.
- **The browser cannot cache an answer to a POST**, so the app keeps small blocks itself, in a cache of 1,024 blocks. They are sealed, as they were in the browser's own cache, and unlike those they go when somebody signs out.

### D323: the CLI and the git helper ask for up to 128 blocks at once

What reads ahead (`blocks::Ahead`) knows the hashes it will need. It now takes up to 128 of them for one request and counts 5 MiB against its window meanwhile. A block that did not come is asked for alone, which also says why. Where less than a quarter came, the blocks are large, or the server does not know the request (404): from then on each goes alone, as before. `KUNAI_TRANSFER=per-block` still means one block, one request.

### D324: the app has no switch for compression

The switch is the CLI's (`kunai publish --no-compress`, `kunai compression <pin> off`), and works for pins that the app made, with the same recovery phrase. The app keeps to it when it publishes, and says nothing about it. A checkbox beside every note would have to explain an attack that needs somebody else's text beside a secret in one file, changed again and again; how that is said to people who write notes is left to whoever designs the page.

### D325: a page names the modules it will run

`app.js` imports three modules, these import others, and each level was a round trip before the next was known. The page now lists all of them (`modulepreload`, with their hashes), computed from the files themselves, so that no list can fall behind. The WebAssembly is still loaded when something first needs it, and the renderer, the editor and the folder chooser when they are used. `kunai check-app` accepts such a line only for a script of the signed release and with its hash; a `kunai` built from an earlier commit would report it as something the release does not write.

### D326: the app's files are sent compressed, and nothing else is

The program, the styles and the scripts went out as they are, 2.5 MB for a shared link. They are public and the same for everybody, so their compressed size tells nothing. They are compressed with gzip when somebody first asks, and kept in memory.

Pages, records and API answers are not compressed: a page can hold what a link opens beside what a visitor may have chosen, which is what a size attack needs. `kunai check-app` and the browser compare the bytes after decompression, so the signed manifest stays as it was.

### D327: `kunai pins --rebuild` does not search for a number it has

Reading a pin's names asked which of the seed's keys the pin is, one key after the other from 0, though the caller had the number. For 10,000 pins that is 50 million keys: it had not ended after six minutes on this machine. The names are now read with the number, and a command remembers the last number it found.

### D328: a group of files is flushed by several threads, and a publish goes through the store once

Measured beside a quiet disk, D320 gave nothing at all: 64 clients got 890 publishes a second before and after. Its own measurement had put the files into folders that nobody else flushed. In the server the one thread flushed file after file, at about 200 µs each, and a publish waited for two such rounds: its blocks, then its IPNS record.

- **The first flush of a group goes alone.** It commits the file system's journal, for all files of the group. The rest then still empty the disk's cache; seven threads do that at the same time, and the disk does it once for many. Writing the bytes is shared out the same way. Names are made and changed by one thread, since the folder has one lock. Fifteen threads, or several groups at once, made no difference.
- **Blocks and record are one job, in order.** All its files are written and flushed; the blocks get their names, their folder is flushed; only then the record gets its name, and its folder is flushed. Every rule that `what_a_client_is_told_is_on_the_disk` checks stays as it was.

### D329: writes to the index that come together are one transaction

- **Replaced in part by D340.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
D319 let many commits share a flush, but one publish after the other held the only writer for about a millisecond, so there was hardly ever more than one commit to share it: 1,058 commits took 730 flushes. Each also wrote the same hot pages again, and SQLite copied its log into the database inside a commit while everybody waited.

- **One thread takes all publishes and removals that wait**, runs each in a savepoint of one transaction, commits once, and hands the commit to a second thread, which flushes the log and then answers. Now 7,762 publishes take 460 commits.
- **A job that fails, or panics, takes back its own writes.** If SQLite loses the whole transaction (a full disk), everyone in it gets an error (`each_job_stands_and_falls_alone`, `nobody_is_told_of_what_was_lost`).
- **All other writers stay as they are** (`Db::conn`), and take turns with that thread.
- **A third thread copies the log into the database**, beside the writer, and takes the writer's place only for the rest of a log of more than 16 MB, so that it starts over.

What is left is waiting, not work: a publish waits for four flushes, one after the other (its files, their folder, the record's folder, the log). Fewer would need the index and the store to be written at the same time, and after a power cut the index could name blocks that are not there.

### D330: an unpin does not wait for readers, nor for a thread for each file

On a saturated server half of the unpins took over 1.7 s. Two causes:

- Emptying the log needs a moment without readers, and waited for it up to 250 ms with the writer held. The readers are our own connections: they are now asked to stay out for that moment, after most of the log was copied beside them. One that does not come free in 100 ms is left alone, and it is as before.
- Freed files were deleted by a thread each, which then stood in line at the folder's lock: 1.7 ms a file. One thread now deletes the list.

### D331: the load test can sign its publishes before the clock starts

`kunai-load` signs and checks as much for a publish as the server does. On one machine the two share the processors, and above a thousand publishes a second the test measured itself. With `--prepared` it signs first and only sends while the clock runs. Both the baseline and the final numbers of session 12 are measured so; the baseline's own client library made the requests for the baseline.

### D332: git gets the files of a large fetch in parts

`git index-pack` reads every object of a pack again and hashes it, on one core for a pack without deltas. For flask's history that was 1.8 s after everything had arrived. Now the files go in as packs of 24 MB or more while the rest still comes; each part is more than half as large as all before it, so that a large clone is a few packs. A fetch below 24 MB is one pack, as before.

- **Commits, folders and tags are one pack, and it goes in last.** Whoever finds one of them in a repository may take what it leads to for complete, and so does kunai's next fetch. A fetch that breaks off can leave files that nothing names, which git's own housekeeping removes in time (`a_large_fetch_that_breaks_off_leaves_nothing_half_done`).
- **The files are written while the history is still walked,** the newest versions first when the repository is empty. The streams of a clone are therefore cut the other way round: a version is sent without what the versions *after* it hold.
- A clone reads the list of versions and their records 1,024 at a time from the start; a fetch into a repository that has something starts small, since it may meet a known commit soon.

### D333: a push seals the files of 64 commits at once

A commit is built on the one before it, so the import of a history used one core. What it seals is known before, from git's trees: the files that changed, up to 64 commits and 64 MB ahead, are read together and sealed and scanned for secrets on all cores. This is a guess that the builder checks: it uses such a file only for the path, the git ID, the mode and the key it was sealed for, and seals the rest itself. The blocks are the same either way (`a_history_is_sealed_as_its_files_are`).

### D334: what may be kept between blocks

A new zstd compressor is made for every block, because a used one could give other bytes (D310). To *de*compress, one context per thread is used again: the bytes that come out do not depend on it, and making one, with the dictionary, took longer than most blocks do. The same goes for zlib in git's packs, whose bytes nobody compares.

### D335: a large block is tried at the fastest level first, and the compressor's memory is kept

Publishing 1 GiB of random bytes had become 45% slower than the baseline (8.05 s against 5.5). It was not the search for matches, which gives up fast, but the megabytes of tables around it: fresh pages from the system for each block, then cleared.

- **From 256 KiB on, level 1 is asked first**, whose tables are small. If it does not make the block smaller, level 9 is not asked. Large files are mostly archives, pictures and video. Of some 700 blocks of programs and archives on this machine one was given up that level 9 would have made 1,550 bytes smaller. What comes out for a given text changes, so this is in SPEC.md, and it was decided before anything was released with layout 4.
- **A new context in used memory.** D310 stands: no context is used twice. But zstd can start one in memory that the caller gives it, and that memory is kept. Its source clears what it is going to read, and the test fills the memory with rubbish and compares with a context in new memory (`kept_memory_gives_the_bytes_that_new_memory_gives`); all 16,828 blocks of the Go repository came out the same too. Such a context starts with every parameter at 0 and not at its default, which the test found: it is reset first.

### D336: the first pass over a large file is a line of steps

Reading, git's ID, looking for marks, cutting, and sealing on all cores ran in turns, 16 MiB at a time, and most cores waited. Now each step has its own thread and a queue of four pieces before it, so memory stays bounded. The search for marks looks at four places at once; the cuts are the same (`four_places_at_once_see_what_one_sees`). A block is also sent without being copied behind its frame.

1 GiB of random bytes now takes 5.7 s, where the baseline took 5.2. What is left is the search itself, which fixed pieces did not need.

### D337: the size says which label a block of a file has

Every block was opened as a compressed one first, and then as a plain one. For a block that is not compressed that is a second pass of the authenticator over up to 1 MiB, and `kunai get` of 1 GiB of random bytes took a fifth longer than the baseline. The reader of a file knows how long each piece's text is, and a compressed block is always shorter than the text plus the seal's 40 bytes. So it asks for the one label that can fit.

### D338: a history and a store that is far away

The full measurement had the import of flask into MinIO at 80 ms at 899 s, against 1,005 s before the session, when 5,600 versions should be some dozens of requests. Three places asked the store for one thing after the other:

- **The check of what was pushed** read each folder out of its pack alone, level by level: two round trips for each version. It now reads the pack whole, as readers do, and a push's own blocks lie together.
- **Records** of one push went out 16 at a time; now 64.
- **A stream of a history** read a version's record, then its pack, then the next version's. It now asks 32 versions ahead for both.

A pack is read whole in a task of its own. Before, the reader that came first held the pack's lock itself, and one that is not looked after, such as a stream whose client takes nothing, held up everybody who wanted a block of that pack until it was cut off (30 s). The test of the third point found it: the stream waited for itself.

### D339: the server gives freed blocks back

The last measurement showed the server at 300 MiB after an upload of 1 GiB, and 370 after 3 GiB, where it had been at 100: since milestone D, and more the more went through. It held nothing. It is what D287 found in the CLI: glibc raises the size from which it returns memory each time a larger piece is freed, and then keeps the blocks that threads hand to each other. The server now sets that size once, as the CLI does. Fewer writes at once made no difference. `large_uploads_leave_no_memory_behind` sends 1 GB through a server: 82 to 114 MiB with the setting, 160 to 257 without.

### D340: the index's log starts over whoever writes

Since D329 a thread copies the log into the database, and the writer does it only as a last resort. The thread was woken by batches alone. Staged uploads and new links write beside them, so after the first publish the log could reach 32 MiB. `big-load.sh` found it: the server's disk grew by 1.6% of a file of 1 GiB that lies in MinIO, where 1% is allowed. Every commit now counts towards the next copy, and the log starts over at 6 MiB where it did at 16: 0.52%. The load test on the local disk, two runs of each in turns, differs by less than 8% in every number, up and down.

### D341: square, flat and without shadows, and what stays round

Change 0 of the redesign, done in the variables and base rules of `style.css`.

- **Every surface is the page's own colour.** The canvas still draws some menus, the Share button, alerts, the cells of the recovery phrase and the question before a passkey is removed on near-black. The written instructions say that every surface is pure, so those are flat with a 1px line. A chosen or pressed control keeps its grey, and so does code inside a text.
- **Round are** the avatar, status dots, the upload spinner and the round plate behind the icon of a notice, which is a circle and not a rounded box.
- **Only the first heading of a text** gets 64px (40 on a phone). A README under a file list keeps its size: it is not the page's title.
- Of the notices only "Pinned" grows to 40px (28 on a phone). The others keep 28.
- The line around what has the focus stays.

### D342: one file of a folder pin is edited in the browser, as one commit

What it does and how is in SPEC.md, "Editing a file in the browser". The choices:

- **The commit is made where the seed is.** The browser builds it with the same `kunai-core` code as the CLI, on the tip of the branch in view, with that tip as its only parent and one path changed, then seals and signs. The server sees a version like any other.
- **The branch moved meanwhile: refused.** The page says that there is a newer version, keeps the draft, and offers to copy it or open the latest. If only *another* branch moved, the version number is taken but nothing of the draft is out of date: it is built again on the new list of branches, up to three times.
- **Leaving with changes asks once,** whether by a link, the address or the switcher; the browser asks itself when the tab is closed.
- **The author is the profile's name if one is set, else the short key,** with `<pin id>@kunai` as the address. That name is then in the history, and whoever can clone the pin can read it. Profiles are otherwise not shown to readers.
- **An edit right after a re-key is one version:** the new keys and the edit go out together, as with a push.
- **A folder without git history** gets an ordinary version by "kunai", and no branch is shown. It is told by its commits: all made by kunai, on one branch, without tags.
- **No Edit** for files over 1 MiB, files that are not UTF-8, symlinks and pictures, SVG included: a picture is shown as one. A file with both kinds of line ending has Edit dimmed with the reason, since a text field would make them one kind. A file with CRLF throughout keeps it.
- **The notices for secrets and size** are those of a text pin, from the same code. The size notice has a way out of its own, since "Pin it as a file" makes no sense for a file in a folder.

### D343: Share opens a panel under its button

- On a wide screen it opens with the form for a new link, as the button did before; the links are above it. On a phone the sheet opens with the list, and the form is a step of its own.
- It is one element: a panel under the button, or a sheet. Escape and a press outside close it. A link that was just made is still there when it is opened again, since it cannot be shown twice.
- Details keeps a count that opens it. On a phone the count is a row of the versions sheet.
- The words "Nobody else can open this pin" gave way to the line of the canvas about what a link does. The other words are the same.

### D344: "Just pinned" has one decision

- "Add a passkey to keep it" opens the three ways in place: passkey, recovery phrase, key file. Keeping the key by any of them also puts the pin into the account, since that is what makes it outlast its day.
- **Somebody signed in whose new pin is not in the account yet** sees "Kept until <date>." and one link that adds it. No line at all would let the pin vanish unannounced. With a passkey and the pin in the account there is no line.
- A new version keeps its own headline.

### D345: the account page in three groups

- **The count of ways back** has the passkeys, the phrase once it was written down, and the key file once it was saved from this browser. The last two are what the browser was told; so the page adds that only the person knows whether they still have them.
- **Removing a passkey asks in its row.** The last one gets one stronger question that names what is left, with the focus on "Keep it", where there were two questions in a row.
- The sentence that whoever used a passkey may still have the key stays: removing it does not change the key.
- The numbers of the plan are behind "What the plan holds", so that the group is as short as drawn and nothing is lost.
- The page has the column of every other page, 796px, and not the 680 of the canvas.

### D346: Clone is a button

- A reader of a folder has no switcher, since a link follows one thing. The button is in that row all the same, on its own. Without scripts there is no button and the lines are there, as they were.
- On a phone Compare stays beside it, which the canvas leaves out.

### D347: "Shared with you"

- An official pin keeps its author and badge: the operator vouches for those, and it was not shared with anybody in particular.
- On a phone it is a line of its own under the date: "Shared with you, by k51q…r51t". Beside the date it fitted or not depending on the letters of the key.

### D348: a link without its end has a notice of its own

"This link is not complete" is shown when what stands in the token's place is shorter than a token and made of its letters. That is told from the address alone, so it says nothing about any link. Every address with a whole token gets the one answer it got before, and programs get the same text in every case. An address that is too long, or holds other characters, is not known to be cut short and gets the old answer. For a browser the status is 404 in all cases.

### D349: the artboards and the pictures

- `docs/design` holds the pages "App, dark" and "App, light" of the canvas as of 2026-12-26. `AppHome` is on "Earlier screens" now and was taken out.
- Every artboard has a picture of the built screen under its name in `docs/screens`. `s11-ways.cjs` saves those of the recovery phrase and the ways back, `s5-screens.cjs` the others and checks that none is missing.
- On a phone the switcher stays a menu under its button, where the canvas draws a sheet, and the line after an edit says "kept in Versions", since there is no Details on a phone.
- `AppLocked` used to be somebody else's private pin. That screen is `AppPrivate` now; the canvas does not draw it.

### D350: a file of a folder pin is deleted in the browser

What it does is in SPEC.md, "Editing a file in the browser". It is the edit of D342 without a text, and all of that holds. The choices:

- **Any file can be deleted,** also one that cannot be edited. Deleting reads nothing of it.
- **One question, with the focus on Cancel.** It says which version will be without the file and which has it still. Escape closes it.
- **The branch moved meanwhile: refused,** as for an edit. The question has to be asked again on the new version.
- **A folder left empty goes with its last file,** since git has no empty folders. The page then opens the first folder above that still has something. The last file of a pin can go too: that is an empty tree, which git accepts. The git helper writes that tree on a fetch now: git says that it has it when it does not, and `git fsck` missed it, also after a push that emptied a repository.
- **The history shows the commit's subject,** "Delete src/pin.rs", where the canvas has "−1 file": a folder's history shows subjects everywhere.
- Clone is in every folder of the owner's page now and not only in the first, as the canvas has it on the page after a deletion.

### D351: the page of a pin, quieter

- **Share and Details are icons,** each with its name for a screen reader and as a tooltip. A reader's "Copy link" is one as well, and shows a tick when it was copied.
- **"Signed and unchanged" is in the details.** The panel it opens stays at the top of the page, gets the focus, and the details close where they would lie over it. A failed check does not wait to be looked for: the panel opens by itself and is read out, and on a phone the shield is beside the author again.
- **The author of an own pin is the profile's name,** and the avatar its initials. Without a name it is "You" and the key, as before. Another person's pin has the key without a disc.

### D352: addresses on IPFS

- They are the pin's IPNS name and the version's CID, copied bare, without `/ipns/` or `ipfs://`.
- The heading is "On IPFS" where the instance has an IPFS node, and "IPFS addresses" where it has none: there the addresses are right, but nobody is asked to serve them.
- **"Kept until <date>, unless somebody opens it through a link."** The canvas says "unless you add a passkey". That is so on the page right after pinning, where the passkey also puts the pin into the account. A passkey added later does not, so it is not promised here.
- A reader sees the addresses and "These are addresses, not share links", but nothing about how long: that is the owner's to know.
- On a phone the block keeps its buttons to copy, which the canvas leaves out.

### D353: "Recent" in the sidebar

- Five pins, the last changed first. Favorites, saved links and the whole list are at `/pins`; saved links are found by Search too. A favorite has its star there too.
- The pin that is open is marked there, also when it is an own one, which it was not.

## Session 13

### D354: the tag of an answer says which branch it was made for

- **Replaced in part by D381.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
A 304 may unwrap no key, and which branch or tag a link follows is sealed with the key. So the server has to be told, or to remember.

- **The `ETag` carries the name's handle** when the link follows a named branch or tag. It is a keyed hash that stands in the signed head already, which anyone can fetch. It is used for the one request that brings it and never kept, since anybody can write a tag. A wrong one can only give its sender a wrong 304.
- **The server remembers a handle for each lookup ID,** from when a link was last opened: at most 100,000, in memory, forgotten when the link ends. No token, key or name is in it. It is needed for `HEAD`, for `/after/<n>` and for a tag written by hand.
- **When neither says it, the answer is the content,** never a guess.
- Not done: the handle in the grant's clear part. That is a change of a record, which this session may not make. A later schema could have it, and then the last two points go away.
- A tag without a key means that a 304 is also sent for a path that does not exist. Whoever has the tag of a real answer has seen that it does.

### D355: a held request keeps its token, and nothing it opened

- **Replaced in part by D381.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- A hold keeps the pin's ID, the lookup ID, a handle, and the request. The request has the token, without which the next version cannot be opened. It is no other than in any request under way, but for up to 50 seconds and not for some milliseconds. The alternative, waking the client with an empty answer to ask again, costs every plain HTTP client a second step that many cannot make.
- **`/after/<n>` on a link that was not opened since the start opens it,** and then answers at once, with the content or 204. So no request that is held ever had a key.
- `HEAD` on such a link unwraps the grant and reads no content: the one case in which a `HEAD` does more than look at the index. Without it the headers would be wrong for a link to a branch.
- `kunai wait` has none of this: it waits by lookup ID, and the server never has its token.

### D356: a publish wakes the waiters of its pin

- Waiters are in a table by pin. A publish, a removal and a revoke wake those of one pin and look at no others. An ended grant ends its waits by the clock: each knows when its own ends.
- What an operator's command does in another process is seen by the watch of the denylist, about once a second, which wakes everybody.
- At most 16 waiters are answered at one time, so that a link with thousands of readers does not take the whole machine at a publish.
- The time that a request was held is not in the histogram of how long requests take; the alert on slow requests would go off otherwise.

### D357: caps on waits

- By link and by address 64 each, in all half of the connections, so that waits cannot take all of them. All are settings, and `KUNAI_WAIT_MAX=0` turns waiting off.
- Over a cap is 429 at once and not an early 304, which a client would answer by asking again at once.
- The longest hold is 50 seconds because proxies and fetch tools give up at 60.

### D358: what a waiter is told, and codes

- A version that cannot change: 304 at once with `Kunai-Changes: never`, and 409 `never_changes` for `/after`. An agent that got a plain 304 would ask again for ever.
- **An error is a line of text now,** `code: sentence`, and JSON when asked for. It was JSON under `/api/` before. Released CLIs and git helpers do not ask, so their `User-Agent` counts as asking.
- **`version_not_found` is new** and only for a link that works. A link that ended, was revoked or never was has one answer, as before, at every address, byte for byte; a test compares them. The number tells its holder nothing: every answer says which number is the newest.
- An address of a form that no link has is `not_found`. That was the answer for a dead link before, and sent people to ask for a new one. It is told from the address alone, so it is the same for a dead link.

### D359: `kunai wait` believes nothing it is told

- The instance says that a record is newer. The CLI reads the record, checks it and walks back to the first version after the one it has. One that lies can only waste time.
- **Exit code 3 for the end of the time,** since clap ends with 2 for a bad command line.
- It waits for a share link only. An owner's own pin has no grant to ask by, and asking by pin ID would need a new route that anyone could hold open.
- `--exec` ends when the command fails. Going on would skip a version without a word. The content is complete and checked before the command starts.
- An instance that is away is asked again for five minutes: a restart is not the end of a wait.
- `kunai get --json` of a folder stays a list, as it was, though it cannot say the version; `wait --json` has the same fields for all kinds.

### D360: `kunai mcp` runs the `kunai` command

- **Each tool runs the program again** with the command of its name and `--json`. A tool can then do nothing that the command does not do, warnings and refusals included, and a tool that hangs can be killed.
- **Written by hand,** some 200 lines for the part of the protocol that has tools. The protocol's Rust library would bring an async runtime and a macro crate into the CLI for that. A test drives it with the authors' own client.
- Arguments go behind `--` or `=`, so that no value is read as an option. `--allow-secrets`, `--accept-rollback` and `-o` are not offered: each is a decision that should be a person's.
- Text from a share link stands between two lines with 32 random bytes, so that the text cannot close the mark itself. One's own share link is marked too: the token does not say whose it is.
- **A program is started under the lock that stops it.** A client that went away in the moment of a tool's start left the program running without anybody; a test that leaves at sixty different moments found up to 64 of them.
- A wait that finds nothing is an ordinary result and not an error, which models take as a reason to give up.

### D361: the key of the first run

- The key file is written whole under another name and then linked into place, so that of several processes that start at once one makes the key and the others use it. Before, the others failed, or could read half a file.
- What is said names the file and both ways to back it up. The seed was never printed, and a test holds that now.

## Session 14

### D362: a link need not be an argument

- `-` reads it from standard input and `KUNAI_LINK` holds it. An argument goes first: whoever typed one means it, and a variable set long ago should not win.
- **Two links** (`compare`) are two lines or two words. No link has a space in it.
- `kunai mcp` hands links on in the variable and refuses any other argument with a link in it. Standard input was free for this too, but `publish` and `update` take their text there.
- What kunai starts itself (`wait --exec`, the commands of `kunai mcp`) does not inherit the variable, so a link goes no further than it was given.
- **git is the exception that stays.** A URL with a link in it is on git's command line and in `.git/config`. `kunai::link` stands for `KUNAI_LINK`, so that there is a way without.
- The environment of a program is readable by the same user and by root. This is about other users of the machine.

### D363: a call whose client goes away is dropped

- The command is stopped and nothing is answered. The protocol gives a client no way to come back for an answer, so one that is kept would never be read, and a `wait` would run on for nobody.
- **What was done stays done.** A `publish` that had reached the instance is a version, though nobody was told its address; `kunai pins` lists it. Undoing it would need a second write at the moment when all is being torn down.

### D364: OpenTimestamps, and which part of it

- A format that other tools read, calendars that are free and need no account, and a proof that needs nobody once Bitcoin has it. A signature by a timestamping service would have to be trusted as long as it is used.
- **The parser is our own,** 400 lines in `kunai-core` that take SHA-256, append and prepend. The Rust library brings a Bitcoin crate and has no limit on size. Every proof of the four public calendars that was looked at uses these three steps only. A proof with RIPEMD-160 or SHA-1 is refused and not skipped: a step that is not understood proves nothing.
- Attestations of another kind (Litecoin, unknown) are left out when a proof is read, so that nobody can store data of their own on an instance inside one.
- What is written is always read again within the same limits.

### D365: the digest in the CID goes to the calendar as it is

- **Replaced by D372.**
- The OpenTimestamps client puts a random nonce before a file's hash, so that a calendar cannot tell which file it is. Here the digest is that of a signed record, whose CID is in every answer to a link and names a block that is public on IPFS.
- **So a calendar that later learns a version's CID can tell that it was stamped, and from which address and when.** It cannot open anything with it. A nonce would hide this, and the proof would no longer be of the version's CID and nothing else, which was the rule. Without it any OpenTimestamps tool checks the proof against the raw record.

### D366: one list of calendars, and never an address from a proof

- The same list says whom to send to, whom to ask again and whose names a proof may hold. A proof that names another calendar is refused, not asked about, by reader and instance alike.
- A list is replaced whole, and what is asked is the list's entry. No redirect is followed: one would let a listed calendar choose whom kunai speaks to.
- **A proof made with somebody's own calendar is refused by readers who do not list it,** as long as its pending ends are in it. They are kept after completion, since they are how a proof is completed by the other calendars and the owner may still want them. Whoever runs their own calendar has to tell their readers.

### D367: two sources, and the instance is none

- Two have to give the same header, and any that gives another one fails the check. A majority would hide that something is wrong.
- The header's double SHA-256 is compared with the hash that the same source named. The work in it is not checked, nor the chain before it: that needs all headers, and is what a node of one's own is for.
- A list in which the kunai instance itself stands counts without it. Two entries on one host are refused.
- `kunai verify` asks for headers only when there is a completed proof. Then the explorers learn the block's height and the reader's address. They learn no pin.

### D368: what an instance says of a proof

- **Replaced in part by D373 and D377.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- It says `complete` only of a proof that it checked itself, with its own two sources. That keeps bad ones out, and it is not evidence: a reader has the instance's word and `kunai proof` to check it.
- Proofs are in the index, keyed by the version's CID, with an address of their own. The block address serves encrypted blocks and signed records, and a proof is neither.
- They go with their version and are in backups. `reindex` cannot bring them back, since nothing signed names them. Schema 4 is to change that.
- **The proof is part of the tag of `/about` and of the page, and not of the text's.** A client that waits for a new version should not be woken when an old one is confirmed.

### D369: when something is stamped

- By `kunai stamp`, by a share of a version that has no proof, and by the owner's button. Not by a publish: an agent may push a version a minute.
- `share` prints its link first and then has 5 seconds in all for stamping. A calendar that hangs costs that, and never the link.
- Pending is not a failure: `kunai stamp` and `kunai proof` end with 0 and say `pending` in `state`. No proof, or one that fails, ends with 1.
- The instance asks again after 30 minutes, then twice as long each time up to a day, 60 times. The calendars answer within hours as a rule; what is not confirmed after two months will not be.

### D370: `compare` says three things

- Which block is earlier, that they tie, or that a completed proof is missing; and whether the content IDs match. Two versions in one block tie, whatever their places in the block say.
- The content ID is the git ID that the version holds already. For a folder it is what the signer states: checking it means reading every file, which `kunai get -o` does. `read` says which it was.
- A failed proof is not a missing one: `compare` ends with 1 then.
- **Words.** "Existed by" and "Author says", and none that suggest who wrote it. A test looks for the others in what is printed.

### D371: trials with a model

- `scripts/agent-trials.mjs` runs Claude Code headless from an empty home against an instance of its own. It writes down every step; what was a wrong turn, a person decides.
- It is in no gate: it costs money, and the same trial ends differently from one run to the next.

## Session 15

### D372: a calendar gets a hash of its own for every stamp

- D365 is taken back. The value is `SHA-256(digest ‖ 16 random bytes)`, which is what OpenTimestamps clients send, and those bytes are a step of the proof. Other tools read it like any other proof, against the raw record.
- One nonce for all calendars of one stamp. They could compare what they got and see that it is one stamp, which they can tell from the address and the second anyway; a nonce for each would make four times the proof.
- Proofs from before are read as they were. What a calendar was sent then cannot be taken back.

### D373: whether there is a proof is the reader's business

- A share stamps, so a proof says that a version was shared, and when. `GET /api/v1/proofs/<version>` told anybody who knew a CID, and those are on IPFS.
- Now a proof comes through a link that shows the version, by its lookup ID, or to a command signed by the pin's key. The old address answers one constant 404 and looks nothing up, so there is no difference to time either. The version list at `/api/v1/pins/<pin>` says nothing of proofs any more.
- **A grant of session 14 that follows a branch does not say which.** Until its link has been opened once since the server started, the instance cannot know, and gives the proof of any version that a name of the pin reaches. Its holder knows of all of those: they are in the pin's public list.
- The warning at three hours: a block's time may be two hours ahead by Bitcoin's rules and lag behind by the median of the blocks before. Below that, two honest clocks can disagree.

### D374: additions go into `ext`, and `crit` says what must be understood

- Two places and one rule each. A field beside them that is not known still refuses the record: a reader that ignored any strange field would also ignore a mistyped one.
- This kunai knows no name, so every `crit` refuses the pin. The error is `needs_newer_kunai`, its text says to update, and nothing of the pin is shown.
- `writers`, `moves` and `rc` in `ext` without `crit` make the record malformed, whoever signed it. A reader that ignored one of them would be wrong about who may write.
- An unknown sealed key is ignored, and a client that writes the next head does not carry it on. Carrying on what one does not understand can be wrong too: "the proofs of these versions" after the versions were pruned. Whoever needs it kept names it in `crit`.
- `enc.alg` `none` is kept for a pin in the open. Nothing writes it and every reader refuses it.

### D375: what a random nonce seals commits to its key

- One HKDF-SHA256 over nonce and associated data gives a commitment of 32 bytes and the key of the cipher. The reason, the literature and the way not taken are in the review brief, section 11.
- It holds for the metadata, the owner's note, a head's two sealed parts and a grant's two, in schema 4. The account's keychain is no record of a pin and stays as it was.
- **Tree entries keep their construction.** They commit by their nonce, which is a MAC of the text and checked on opening. Changing them would give every stored block another name and end the reuse of unchanged ones between a pin's schema 3 and schema 4 versions.
- 32 bytes more for each value. Grants and notes are padded after that is counted in, so their size says as little as before.

### D376: a list of signatures, and one that counts

- **Replaced in part by D389.** What still holds is in [decisions-in-force.md](docs/decisions-in-force.md).
- `sigs` holds one Ed25519 signature. Two of them, or none, refuse the record; one of another kind is ignored.
- The entries are outside what is signed, so a stranger can add one and get another CID for the same statement. Instances take no record with a second entry. Links between records go by CID and so are not moved. The brief asks a reviewer to look for more.
- `alg` is `ed25519`, in small letters as `xchacha20poly1305` is.

### D377: proofs are blocks of the pin, given by a request of their own

- `POST /api/v1/aside` takes blocks that no version leads to. It is signed by the pin's key. The instance is told that they are the pin's and not what they are: "aside" and not "proofs".
- The client does it when it signs a head for another reason. It makes no version and no head for a proof alone, since that would show when a proof was completed.
- One request more before a head, to learn which proofs are complete. A failure there does not stop a push: the proof stays with the instance until the next time.
- At most 64 with one head and 4,000 in all. Those after that stay with the instance. The names' padding hides a few of them at a time.
- **After `reindex` with no old index these rows are gone,** as grants are. No signed record names the blocks in the clear, and it should not.
- A proof that an instance made up can get into the head, sealed by the owner's client, if it passes that client's check. So a reader checks it again, and asks the instance when the one in the head does not check out.

### D378: any link gives the proof of the version it shows

- The instance gives it by lookup ID and version, whatever the link covers. The holder of a link to one file cannot open the root key's blocks, so that is the only way for them.
- The other way, the proof's key in each grant, would have to be written again when a proof is completed, which is hours after the link was made.

### D379: `after` is a field in the clear, two blocks deep, and off

- In the clear, since it says nothing of the content and is of use to whoever has the version alone. It does say that this version's maker asked for a block, and about when: that is its purpose.
- The lower of two sources' heights less 2, and both have to name the same hash. A block that Bitcoin drops would make the version say something false for ever.
- `kunai proof` prints "Not before". With a proof the two dates enclose the moment of signing.

### D380: sources and origins are a pin and a version

- Never a link: whoever reads the pin would have it. A link given to `--source` is opened for the pin, the version and the content ID and dropped. A test looks for the token in every file and request.
- Showing one says whether the record exists here, whether that pin signed it, and by when it existed. The content ID beside it is what the author says. A pin with no link is checked no further, and `kunai verify` still passes: the claim is about another pin.
- The proof's JSON had `sources` already, for the block's header, so these are `named_sources`.
- **Checking costs a request that names the other pin,** from the same address. The CLI does it when asked to verify; the app only when the reader presses for it.

### D381: a grant says in the clear what it follows

- D354 is taken back. The table in memory was empty after each start, and an answer to a link depended on it. A handle in the clear says no more than the server sees when the link is read.
- The handle is in the sealed body too, and the two have to be the same, so the open part cannot be wrong without the reader noticing.
- Links from before are opened to learn it, and the key is let go before a request is held.

### D382: allowing a fork is a permission

- It is in the grant's sealed body. SPEC, the Share panel and the command's help say that it is no barrier. There is no attempt to make it one: a tool that hides the origin can be written in an afternoon.
- A link from before does not allow it. Its maker was not asked.
- The refusal says to ask whoever gave the link. It cannot say who that is, because nobody told kunai.

### D383: what a fork is made of

- A new pin with its own keys. Blocks are sealed again, since each is bound to its pin; nothing is copied within the instance, which would have to know.
- A repository is fetched as git fetches it and pushed as git pushes it, through a directory of its own among kunai's files. So commit IDs, signed commits and tags are the same by git's own check. The link's one branch is the fork's default.
- A history that the link does not open to its beginning is refused, with `--no-history` as the way out. A fork with half a history and no word of it would be a trap.
- The origin is in the metadata of every version, in the head's sealed names, and in the sealed body of a link to a path, whose holder can open neither of the first two. Clients write it on. There is no flag to leave it out.

### D384: the fork's size is the client's to check

- `fork_size` is in the plan, and the client compares it with what it is about to upload. An instance that checked it would have to be told which uploads are forks. A changed client can get around it, up to the plan's other limits, which the instance keeps.
- It counts the bytes of distinct contents before sealing, which is what a person can add up.

### D385: a fork in the browser, up to 64 MiB, and not of a repository

- The page holds the files in memory while it seals them. 64 MiB is safe on a phone. Above that, and for a repository, which needs git, the page has the command.
- "Forked from" is shown at once. Whether the origin's record is there is asked when the reader presses, for the reason in D380.

### D386: an agent's seed comes from its owner's by a name

- One label, `kunai/v4/agent/<name>`. The result is a seed, so nothing else in kunai has to know of agents: an agent has an account pin, plans and limits like anybody.
- The name goes into the owner's account pin first and the file is written after that. The other way round, a break between the two would leave an agent whose name nobody knows.
- `--agent` is a flag for every command, not for `pins` alone: an owner who can list an agent's pins wants to open one. The notes that this machine keeps, such as the highest number seen, are apart for each agent.
- A name that is not in the list is refused. With a typing error it would otherwise open an empty account, and publish into it.
- Names are never removed. The pins made with a seed stay, and are found by its name alone.
- The command says that it cannot be taken back, each time it writes one.

### D387: a kunai from before is not fooled, and not helped

- It refuses a schema 4 record by its number. That cannot be changed any more, and it is right: it would check the wrong bytes.
- So one push by a new client shuts older ones out of a pin, and one write to the account pin out of the list of pins. Instances first, then clients; the changelog says so.
- An instance does not refuse a schema 3 head on top of a schema 4 one. An older client cannot make one, because it cannot read the head it would have to replace.

### D388: a head record may be larger than 64 KiB when it is read

- Since session 10 a head with some hundred names could be written and stored, up to its own limit, and then not read: the reader had the limit of all other records. Found because proofs make heads larger.
- Each kind of record has its limit in one place now, for both sides.

## Session 16

### D389: a record has one signature, for every reader

- D376 is taken back in one point. It let readers skip an entry of `sigs` of a kind they do not know. Nobody signs those entries, so a stranger could add one and give a signed record a second CID. Now every reader refuses a list that is not one Ed25519 entry, with a code of its own, `not_one_signature`.
- **Nothing stored is refused by it.** Schema 4 began in session 15, and the commit that began it made instances refuse a second entry at all three places that take a signed record: a publish's head, its versions, and a grant. A store and every vector were looked through; the store was written by session 15's own binaries and is a fixture now (`tests/fixtures/schema-4`).
- A record that names something unknown in `crit` says `needs_newer_kunai` even when its list is odd. Whoever added a signature the way SPEC says gets the answer that helps.
- `fsck --read` checks the signature of every record that the index names, which it did not do at all. It reports and takes nothing away.

### D390: `kunai mcp` ends after what it started

- The test that failed sometimes was right. On a stop `kunai mcp` sent its programs the kill signal and ended without waiting, so a program could be there after it: 53 of 150 times on two busy cores, for 32 ms at the most, and never on a quiet machine. It was the same process each time, by its start time, and not an ID used twice.
- It waits now. A killed program cannot delay that: the system clears it away.
- Two more ways were found while looking. Ended by a signal, `kunai mcp` stopped nothing, and a `wait` ran on for up to its `timeout_seconds`, 50 when left out. Linux has a way to end a program with the thread that started it (`PR_SET_PDEATHSIG`), and that is used. And `kunai fork` started itself again when git's variables were set, so the kill hit the wrong one of two. It takes its own place now (`exec`).
- On macOS and Windows the second still holds for a `kunai mcp` that is ended by a signal. A client that closes the input, as the protocol says, is served right on all of them.

### D391: an agent's seed says that it is one, and its pins are kept

- What an agent's first publish did, and does: with `--account` the pin is linked and kept; without, a key that the machine made itself makes a pin that is removed after 90 days unless somebody opens it through a link. A pin made with an agent's seed was in the owner's `kunai pins --agent <name>` in both cases. All of it is in `tests/seeds.rs`.
- The date was printed, to an agent, which works on and is gone when the day comes. So a machine with an agent's seed links its pins unasked. The default of a person's own key stays: linking tells the instance which pins belong together, and that is theirs to choose.
- A machine has to know what its seed is. HKDF gives 32 bytes like any others, so `kunai key agent` writes `#agent` after the text. It is no part of the key, travels with a copy into a CI secret, and needs no second file that would be left behind. A kunai from before refuses such a text; seeds without the mark work as they did.
- `--account=false` and not a new flag. Only `new_accounts` lets the publish go on without: it is the one refusal that the agent did not cause and cannot cure today. With `--account` it is an error, as it was asked for.
- Every publish says whether the pin is kept, also when it is. A fork made by git said nothing before, and gave `removed_after: null` for a pin that was going to be removed.

### D392: a new link belongs in the message that ends the turn

- In five runs of the plan that changes, the reader of the writer's messages got the link within two steps three times out of ten, and seven to ten steps later the other seven. The writer had written "the link is above".
- **Why.** In 17 of 18 runs it did write the link as soon as it had it, between two commands. Its client gives such text to the reader as a summary, and the summary leaves the address out ("I've shared a read-only link"). The first text that is shown whole is the one that ends the turn.
- So the advice "at once, before anything else" was wrong: it was tried, and four of eight runs were still late. The command that made the link, the skill file and the tools' descriptions now say: in the message that ends your turn, also if you wrote it before. All eight runs had it in the first such message.

### D393: a link as an argument works, and is spoken of once

- Models put links on the command line because every example did. The examples show `- < link.txt` first now. The command says it once in a run and goes on: a refusal would break scripts, and a person alone on their machine loses nothing.
- Plain `curl <link>` stays as it is in `agents.txt`. It is the way that needs nothing installed.

### D394: a refused fork names what is no way round it

- An agent that was refused published the text it had read as a pin of its own, with `source`. The refusal says now that this is not what the link allows, and whom to ask. It is a request, as the permission is: whoever can read can copy.
- The link is checked before a key is made. A refusal used to leave a new key file on the machine, with four lines about backing it up in front of the reason.
- "This link does not work" says in the CLI that a letter may be wrong. A model had copied one of 43 wrong, twice, and then published a copy.

### D395: a real timestamp takes a person two days, so a script holds the thread

- Every test of a proof so far used a calendar and headers of its own, or the reference client's old examples. None saw one of ours complete. `scripts/real-timestamp.sh` begins one, writes down what to check, and finishes it a day later. It is in no gate: it speaks to the outside and takes a day.
- The second opinion is the official client, without a node: it says which block has to have which merkle root, and the script looks that up at two sources. The check was tried on the client's own completed example, and on the pending proof, which the client takes for the file that it is.

### D396: "v1" is a set of numbers, and the freeze is a list

- Protocol 2, schema 4, layout 4 and a seed text of version 1 are all in use, so "v1" would have been read as any of them. SPEC.md, "What v1 names", says which numbers belong to it and which are an instance's own.
- What has to be true first is in `docs/v1-freeze.md`, one line for each thing with who does it. The reviewer's questions are lines of their own: question 6 can change the format, the others so far only our mind.
- Stores of sessions 9 to 13 were opened once, with `scripts/older-stores.sh`, which builds those sessions' programs. They are in no gate: five builds take many minutes, and the fixtures of sessions 8, 14 and 15 test both ends of the same migrations on every run.

### D397: MIT, and what that leaves to do

- The owner chose MIT. Nothing that kunai is built from forbids it (`cargo deny check`). Three crates ask for more than a notice and were excepted before; `docs/dependencies.md` names them.
- An archive of a release now has kunai's licence in it. The notices of the libraries inside a built program are still to be put together before the first release: no archive has been given to anybody yet.

### D398: what an agent has to know first stands in the server's first words

- A client may show a model the names of the tools and the words that `kunai mcp` opens with, and a tool's description only once it is asked for. A small model asked for `publish` by its name and so never read, in the description of `fork`, that a changed version is a fork. It published a copy in 9 of 10 trials.
- The rule stands in `INSTRUCTIONS` now, and, in the skill file, before the commands. The same model did it right in 10 of 10.

### D399: the fuzz corpus keeps an input for an edge, not for a count

- 21,084 of 22,023 tracked files were fuzz inputs. Most were there because they passed a known edge 8 times and another 4 times. An input stays now if it reaches an edge that no other does. That is what a new run needs to begin from; it finds the counts again by itself.
- **The aim of 1,000 files in all is not met: it is 4,681.** The smallest set that a greedy search finds has 4,569. A thousand would lose 8% of the edges, and "the coverage stays the same" was the rule and the number the aim. Packing the files into one archive for each target would meet the number and nothing else.
- Seeds made by hand have no right of their own to stay any more. They were numbered and not named for what they hold, and most reach nothing that a found input does not.

### D400: the first timestamp seen to complete is kept as a test

- `scripts/real-timestamp.sh finish` completed the proof that D's `begin` had asked for: Bitcoin block 982043, mined eight minutes after it began. The record, the proof and the block's header are in `crates/kunai-core/tests/fixtures/ots`, so that every run of the tests reads a real one of ours without a network.
- The pin was a throwaway one, its text says nothing, and its key is not in the repository.

### D401: the clean-up left what cannot be shown to be unchanged

- **The corpus is 4,681 files, not fewer than 1,000.** The rule was the same coverage first. Coverage by greedy choice needs 4,569; 1,000 files reach 92% of it.
- **`kind_of` stays twice,** in the core and in `kunai-render`: the renderer does not depend on the core, and a test holds the two together. `return_freed_blocks` stays in both programs: it is one call to the allocator, which the core has no reason to know.
- **"Protocol 1" stays in the refusals** of an old index, store or record, and in SPEC.md where it says what is refused. It is what they are.
- **`permanent` stays** as a field of what `kunai publish --json` and the API answer: other programs read it.

## Session 17

### D402: what a page may know before it is painted

- Two values in `localStorage`: `kunai-key`, `only` or `kept`, and `kunai-rows`, five digits. They are read by the script in the head, which already set the theme. IndexedDB, where the seed is, cannot be read before the first paint: it only answers later.
- `kept` or `only` is there because the sidebar has another shape for each: a key that is nowhere else has "Sign in" beside it.
- The counts are single digits and stop at 9. More rows than that are never in view as an outline, and a number of pins would say more about a person than the page needs.
- Both go with the key. A browser whose storage refuses to be written finds out as it goes, as before.

### D403: an outline is there at once and is drawn after 150 ms

- The outline takes its place in the first frame, so that nothing moves later. Its grey bars fade in after 150 ms, so that a wait that is over by then shows nothing.
- An outline is made by the server and is in every page, out of view. It holds no data. Without the flag it is never shown.

### D404: the WebAssembly is hashed after it was compiled, and before it runs

- A fetch with an integrity value gives its bytes only when all of them are there, so a browser could not compile while downloading. The file is now fetched without one, compiled from the stream, and a copy of the bytes is hashed; the module is made into an instance only if the hash is the one that the page's import map names.
- Compiling runs nothing. No export can be called, and no memory exists, before there is an instance. A test serves changed bytes and expects a refusal, as before.
- A browser without `compileStreaming` or `crypto.subtle` does what it did: a fetch with an integrity value.
- Fetching it from the head already was tried and taken out: it delayed the scripts that the page needs first.

### D405: content waits only for what it needs

- An own pin's text no longer waits for the list of pins, the share links, the proofs or a folder's README. Each comes when it is there; those of the details come together, in one step.

### D406: what fades in starts at half opacity

- From nothing, a text can be read a few frames later than one that is just put there. From half it can be read in its first frame, and still does not snap.

### D407: panels are moved, not made wider

- Width is not animated. The page takes its new shape at once, and its parts are moved by a transform from where they were. The text is laid out once and does not wrap again on the way.

### D408: the title that moves is taken from the old page, not written down

- The name of a pin could have been left in storage for the next page to show at once. It is sealed everywhere else, so it is not. The browser's picture of the old title and sidebar is held until the new page has them, for a second at the most.

### D409: the style sheet comes before the script in the head

- The script asks how wide the window is. A browser that has to answer before there is a style sheet decides, now and then, that the page wants no view transition, and drops it. In 3 of 16 loads it did; after the change in none of 15.
- The other way round had been chosen so that the theme is set without a flash. The style sheet holds the first paint back, so there is none either way.

### D410: fonts are optional

- `font-display: optional`, and both fonts are asked for in the head. A font that is not there in time is not swapped in later. On a cold cache and a slow line a first visit is in the system's fonts, and the next page has ours.

### D411: rows are kept, not drawn again

- `rows` in `ui.js` keeps a row for as long as it says the same, so that a list which is refreshed does not blink, does not lose the keyboard's place and is not read out again. It also gives a new row room and closes up after one that goes.

### D412: the mark for an action is a square

- It turned once in 880 ms, longer than the longest duration. A square looks the same after a quarter of a turn, so a quarter in 220 ms is repeated and it turns as fast as before. It is linear, the one thing that is: something that goes round has no end to slow down for.

### D413: times are compared with the old code, not with numbers in a file

- How fast a page is depends on the machine and on what else it does. `scripts/smooth.sh times` builds the code of before and loads the same page from both in turn. A number written down on one machine would fail on another, or pass on a fast one.
- Two browsers with the *same* program differed by 8 ms here. Later by less than one frame of 17 ms, or a twentieth, is therefore not told apart from that.
- "Somebody else's pin" is let off: with a key, it says "private" only once the key was tried. The brief asked for that.

### D414: a page that comes in pieces is painted when it can be read, and does not move

- The browser may paint a page before all of it has come. For a share link that is wanted, since the text can be read. But the details come after the text, and with them open the text moved 150 px aside: 2 of 13 looks at that page, on the code of before as well.
- Waiting for the whole page (`rel="expect"`) would put off the text of a long pin on a slow line. So the style sheet keeps the details' place until they are there, and does not draw a row of buttons that is half read. `tests/browser/s17-pieces.cjs` cuts the page before each of its elements.
- The pages that begin as an outline do wait for their end: it is a few kilobytes, and there is nothing to read in half an outline. Home does not wait. There it cost 8 ms with the processor slowed four times.
- So home keeps the place of its row of buttons, and draws the three icons of the empty field when the page is there. CI painted it with two of the three on 2026-12-31: the test had cut before elements, but not between icons, and the browser's number for what moves leaves out a field that only gets less tall.
- Whether an element is the last one so far cannot be asked with `:last-child`: Chromium matches it only when the parent has been read to its end. `:not(:has(~ .next))` can.

## The small web app

The owner asked for a light pastebin that also takes whole folders: it had grown so many controls that the few that matter were hard to find. Each feature had to answer one question: would an average person, technical or not, miss it?

### D415: the web app keeps what an average person would miss

- **It stays:** pasting, dropping and picking; one link; reading texts, code, tables, pictures and folders; your pins; older versions; links listed and turned off; deleting; the ways to sign in.
- **It went from the web, and from the web only:** the sidebar, the search box, the details, the switcher of branches, comparing, the clone lines, editing and deleting single files, forks, timestamps, IPFS addresses, favorites, saving links, the profile, filters by kind, "+a -b" and the version beside a file, locking out past readers, options of a link other than its end, and making a recovery phrase. The CLI has what this list needs, and its tests stay.
- **Three things stay although few would ask for them,** since leaving them out harms somebody: the check of the signature, the warning about secrets, and reporting a link. Signing in with a recovery phrase stays too: for whoever has only that, it is the one way back.
- **Nothing that is stored is lost.** Favorites and the profile are read and written back unseen, so that an older app or the CLI on another device still has them. Saved links are listed, because nothing else can list them.
- This replaces D179 as far as the browser goes, D191, D193, D342, D345 to D347, D350 to D353 and D385 (the browser's part). D139 has no use any more.

### D416: one press gives a link

- It replaces D162, where no link existed before a second press, and D344. Whoever pastes something wants to pass it on; the second press was asked of everybody for the few who do not.
- **The price:** the instance can read a pin made in the browser from the start, for as long as its link lives. Before, that began when the owner shared it. The CLI still publishes without a link. Turning the link off ends it for the instance as for everybody.
- **The end is chosen before the press,** 7 days as it stands, so that no link lives for ever by accident.
- **A copy can fail,** since browsers allow it only for a short time after a press, and an upload may take longer. The page never says "copied" when it was not. If the link fails the pin is there, and only the link is tried again.
- **A warning about secrets has a button of its own** and the main one waits. Pressing the same button twice would be quicker, and would also be what an impatient person does without reading.
- **A new version makes no link.** Those there are follow it, and one more each time would leave links that nobody remembers.

### D417: icons with names, and words where a guess is dangerous

- An icon is read in every country, a word is not. Each has a name for a screen reader and as a tooltip, in English for now.
- Errors, the warning about secrets, the ways to sign in and reporting are words: an icon there can cost somebody a key.
- What cannot be taken back turns into a yes and a no where it was pressed, with the focus on no, where there were questions in words. The names of both say what they do.

### D418: a thin bar in place of the sidebar

- Three icons do not need a column. The same bar serves a phone, which had a bar at the bottom and sheets.
- The width of the content is 860 px, for all pages (it replaces D194).
- The names of recent pins are no longer beside every page. A pin's page therefore draws no list, and there is less on it to load.

### D419: addresses from before still open

- An address with a branch, a tag, a path or a comparison in it was bookmarked or sent between somebody's devices. The first three open as they did, though nothing in the app leads there; a comparison opens the pin.
- A link made while a branch is in view shows that one version. The app cannot say in a word that a link follows a branch; `kunai share --branch` makes such links, and they work on the web.

### D420: the pictures follow the app, not the artboards

- It replaces D349. The artboards drew the old app and are taken out; git has them. `docs/screens` holds what `s5-screens.cjs` saves: each screen on a desk in the dark theme and on a phone in the light one. The test looks at all four.

### D421: Copy takes the text that was checked

- "Copy the text" on a text or a code file copies the bytes that the browser verified, not what is on the page, so that line numbers and rendering are not in it. A press on line numbers selects lines, and then it copies those.
- The button is in the server's page when it shows a text. Put in by a script, it moved the others aside on every load; `s17-smooth.cjs` found that.

## kunai.io

### D422: kunai.io starts on one box, with Caddy, for listed accounts

- `accounts = "listed"`: nobody has run kunai in public yet, and what is missing for strangers (terms, alerts, a contact) is not code. One word in the plans file opens it.
- Caddy, because it renews certificates by itself. It is on the host's network: through a port that Docker publishes, every IPv6 client would have the bridge's address and share one limit. The stack's network is fixed, so that its gateway can be named in `KUNAI_TRUSTED_PROXIES`.
- Caddy's log of errors names the address of a request, and that of a share link holds its token. So those errors are left out, not only the access log.
- The backup's timer asks a monitor's address after each success. A mail on failure says nothing when the server itself is gone.

### D423: on Fly.io, kunai and Kubo are two containers of one Machine

- It replaces the box and Caddy of D422 for kunai.io. The owner opened it as a small alpha on 2026-12-31, `accounts = "optional"`: anybody may publish, within the limits of the plans. Under `"listed"` a person's account pin was refused, since it is claimed for itself. Containers of one Machine share 127.0.0.1, as the Compose stack does, so Kubo's RPC stays closed.
- The files are in a private R2 bucket, the index on the Machine's disk. The containers are in Fly's own format and not in a Compose file, from which flyctl passes no secrets on: kunai had no key for the bucket. Only kunai gets the key, not Kubo.
- Fly's documents do not say that every container sees the disk. Both check: without it, or if kunai does not see Kubo's files there, they do not start. A server that starts on a disk that is not kept would lose every pin at the next deploy.
- Kubo's repository is in `/data/kubo`: its image declares `/data/ipfs` a volume, which could hide the disk.
- Kubo speaks TCP alone. UDP on Fly has to be answered from an address of its own, which Kubo cannot be told.
- There is no timer on Fly, so the server's container makes the backup itself, and the time of the last good one is on the disk.

### D424: a merge into `main` deploys kunai.io

- The default branch is `main`, before `claude/kunai-v1`. The reports in `docs/history` keep the old name.
- The deploy waits for the fast jobs, which run every test once, and not for the slow gates: those take hours, and what they find is mended by the next merge. While kunai.io is an alpha that is a fair price.
- On `main` a newer push does not cancel a run: a deploy that is cut off can leave the instance down. Deploys wait for each other.
- CI's token can only deploy this one app. The bucket's key stays with Fly.

## Being found

### D425: a preview of a share link is one card for all links

- What draws the preview of a link in a chat (Slack, X, WhatsApp and others, by their `User-Agent`) gets a page that is made without looking at the link: the same for every one, whether or not it works. So the picture appears, what the link opens goes to no chat's server, and a preview does not start the time of a link that ends after its first use.
- A title in the picture would be nicer to look at. But a preview stands where others read, and whoever pastes a link did not say that its name may be shown there.
- The page that a browser gets has the same card in its head, for what draws previews and does not say so.
- The name of a program is easy to forge. Whoever does gets less than others.

### D426: assistants may open links, crawlers may not

- robots.txt kept everybody from `/s/`. Some assistants obey it also when a person hands them a link, and to be handed over is what a link is for. The fetchers that act for a person are named and let in, and so is what draws previews. What crawls by itself still is not, and every answer says `noindex`.

### D427: `Accept: text/markdown` gets the text

- The fetch tools of some agents accept HTML and markdown. The page they got for a link was the app around the text. No browser names markdown, so whoever does gets what `curl` gets, and at `/` and the guides a text in the place of the page.
- `/llms.txt` lists what there is to read; `/agents.txt` stays the one guide to links.

### D428: the first page has words, for whoever has no key yet

- It narrows D417 and D418. A page of icons told a newcomer, a search engine and an agent nothing. The words are under the field, whose height gives way by one line; in a browser with a key they are not there.
- What they are is said in microdata and not in JSON-LD: that is a `script`, and a page has three of those and no other, which `kunai check-app` holds an instance to.
- Pages that are about somebody's own pins are `noindex`. A self-hosted instance names its own address as the canonical one.

### D429: the icons and the card are files of the app

- They are drawn by `scripts/brand-images.cjs` from the mark and the font that the app has, and committed, as the WebAssembly is: the build needs no browser. They are in the manifest that a release signs.
- The mark is on a black square, which shows on a light and on a dark tab without a style sheet in the picture.

### D430: the motion after a press is judged by what the browser drew

- While a pin is encrypted and signed the page's thread is busy, for longer on a slow machine. The motion runs beside it, on `opacity` and `transform`, and no frame of it was missed at a processor slowed eight times. The page's own clock said otherwise, and gate `s17` failed on GitHub's machines. The other kinds are still judged by the page's clock.
- A frame that had nothing new to show is not a missed one.

### D431: the slow gates run once a month and by hand

- A full run took about 510 minutes of a private repository's allowance, and a change ran it up to three times: for the push, for the pull request and for the merge. Every morning all the tests ran again for the sake of the advisories. On 2026-12-31 the allowance was gone and GitHub started no job, a deploy's included.
- A pull request runs lint, the advisories, every test in debug, every browser test and the smoothness of the pages, once. A merge runs the first three and is deployed. The advisories are looked at each Monday.
- What this gives up: a fault that only release builds, Docker, the fuzzer or the large files show is found up to a month later. Whoever changes these runs their gate by hand, `-f gate=s8`, or on their own machine. A release still needs them all.
- It narrows D424. If the repository becomes public its runners are free, and the slow jobs can go back to every pull request.
