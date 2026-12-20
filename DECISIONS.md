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
