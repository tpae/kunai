# Brief for a cryptography review

For a reviewer from outside, who has a few days. It lists each construction that
kunai made up, exactly how it is built, what it must guarantee, where its test vectors
are, and what its authors could not answer. SPEC.md is the format's definition; this
says where to look hard. **Nobody outside the project has reviewed any of it.**

The primitives come from published crates: XChaCha20-Poly1305 (`chacha20poly1305`),
HKDF- and HMAC-SHA256 (`hkdf`, `hmac`, `sha2`), Ed25519 with strict verification
(`ed25519-dalek`, `verify_strict`), randomness from the system (`getrandom`; in the
browser `crypto.getRandomValues`). All uses of them are in `crates/kunai-core`, about
400 lines: `crypto.rs`, `keys.rs`, `grant.rs`, `keychain.rs`, and the opening and
sealing calls in `tree.rs`, `verify.rs`, `rekey.rs`.

Vectors are in `crates/kunai-core/vectors/v2.json`, and those of sections 8 and 9 in `v4.json`. The first were made by a second
implementation in Python (`scripts/verify.sh 1`) and are checked by
`crates/kunai-core/tests/vectors.rs`, natively and in WebAssembly.

Notation: `HKDF(k, info)` is HKDF-SHA256 with no salt, 32 bytes out. `‖` joins bytes.
`pin` is the pin's 32-byte Ed25519 public key.

## 1. Deterministic nonces

**Why.** An unchanged file must seal to the same bytes, so that its block keeps its
name (a hash) from one version to the next.

**Built** (`crypto::seal_det`, vectors `rule_sealing`):

```
nonce key = HMAC-SHA256(K, "kunai/v2/nonce-key")
nonce     = HMAC-SHA256(nonce key, AD ‖ plaintext)[0..24]
sealed    = nonce ‖ XChaCha20-Poly1305(K, nonce, AD, plaintext)
AD        = "kunai/v2/file" ‖ pin   or   "kunai/v2/symlink" ‖ pin   or   "kunai/v2/tree" ‖ pin
            or   "kunai/v3/gitlink" ‖ pin   (session 10: the commit ID of a submodule)
            or   "kunai/v4/file" ‖ pin   or   "kunai/v4/tree" ‖ pin   (session 12: compressed, section 8)
            or   "kunai/v4/pieces" ‖ pin   (session 12: the sizes of a large file's pieces, section 9)
```

`K` is one path's sealing key (section 2). Used for file blocks, chunks, symlink
targets and the entries of folders.

**Must guarantee.** Confidentiality but for equality: two equal plaintexts of one kind
at one path in one epoch are seen to be equal, and nothing else is. Readers compute the
nonce again and refuse any other (`crypto::open_det`), so a sealed block must also
**commit** to its key and plaintext: nobody, the pin's owner included, may make one block
that opens to two texts under two keys.

### Why a nonce never repeats under one key

1. Every use of one `K` with a deterministic nonce has a nonce that is a function of
   `(K, AD ‖ plaintext)`. `AD ‖ plaintext` determines both: the three labels of `v2` differ in
   their tenth byte, those of `v3` and `v4` differ from them in the eighth, those of `v4` from each other in the tenth (`f`, `t`, `p`), and each has one fixed length, so no AD with its plaintext reads as
   another AD with another plaintext.
2. If two uses have the same AD and plaintext, nonce, key and message are all equal, and
   so is the output. The keystream is reused on the *same* message, which shows equality
   and nothing more.
3. If they differ, their nonces are 192-bit truncations of HMAC-SHA256 at two different
   points. With HMAC as a pseudorandom function, among `q` different messages under one
   key two share a nonce with probability about `q² / 2^193`. At `q = 2^40` blocks for
   one path, more than any pin may hold, that is `2^-113`.
4. No key is used with both kinds of nonce. Random nonces are used under the metadata
   key, the owner's key, a grant's wrapping key and a keychain's wrapping key, all of which
   come from their own HKDF labels.

**Where the argument is weakest,** in order:

- **`K` is used twice:** as the key of HChaCha20 and as the key of HMAC-SHA256. No attack
  is known on using one uniformly random key in two unrelated primitives, but steps 1 to 3
  assume it, and it has no proof here. Deriving the two from `K` separately would have
  avoided the assumption. Changing it now changes every block's name, so it is a format
  change.
- **Randomness for the other keys.** `enc.meta` and `enc.own` are sealed anew with a random
  nonce for each version, as many under one key as the plan allows versions (200,000 in the
  example plans; 10,000 before session 10). 192 random bits are plenty if the
  generator is sound. A machine restored from a snapshot that repeats its generator's
  state, or a browser with a broken one, would repeat a nonce on *different* plaintexts:
  that gives away their XOR and lets the authenticator be forged. A synthetic nonce (HMAC
  with extra randomness) would not have this failure. The number of the version is in the
  AD, which does not help the keystream.
- **Commitment is by our argument alone.** To open one block to `(K1, m1)` and `(K2, m2)`
  with both nonces right, one needs a collision of the first 192 bits of nested
  HMAC-SHA256 with chosen keys: about `2^96` work by birthday. This was not a goal when the
  format was made; it was added to readers in session 9.

**What equality shows.** Blocks of equal bytes in one file (runs of zeros in a disk image)
are equal blocks; going back to an old text brings back its block; both are visible to
anyone. File sizes are not hidden.

## 2. A key for every folder and file

**Built** (`keys.rs`, vectors `rule_node_keys`):

```
root key(index, epoch)     = HKDF(seed, "kunai/v2/enc/<index>/<epoch>")
child key(name, epoch)     = HKDF(parent key, "kunai/v2/node/<epoch>/<name>")
sealing key                = HKDF(node key, "kunai/v2/seal")
tag                        = HKDF(node key, "kunai/v2/tag")[0..8]
metadata key               = HKDF(root key, "kunai/v2/meta")
owner's key(index)         = HKDF(seed, "kunai/v2/own/<index>")
signing key(index)         = Ed25519 from HKDF(seed, "kunai/v2/pin/<index>")
```

Numbers are decimal; a name holds no `/`, so labels cannot be confused. Keys are chained
to at most 512 levels.

**Must guarantee.** A node's key gives everything below it and nothing beside or above it.
Tags, which are public, say nothing about the name or key they come from.

**Tags** stand in the clear, 8 bytes for each entry of a folder's block. The holder of a
key for one path finds the way down with a list of tags (the route in the grant), and
checks that the last one is that of the key they hold. A tag is a name for lookup and not
the proof: the proof is that the block opens under the key, and that its hash is in the
signed version.

**HKDF is run with extract on an already uniform key** at each level, with no salt. That
costs time and should do no harm.

## 3. Share links: tokens and grants

**Built** (`grant.rs`, vectors `rule_grants`):

```
token     = 32 random bytes, 43 characters in the link
lookup ID = HKDF(token, "kunai/v2/grant/lookup")
wrap key  = HKDF(token, "kunai/v2/grant/wrap")
body      = seal(wrap key,    AD "kunai/v2/grant/body" ‖ pin ‖ lookup ID, pad({key, epoch, name, route}))
own       = seal(owner's key, AD "kunai/v2/grant/own"  ‖ pin ‖ lookup ID, pad({path, label}))
grant     = {origin, pin, lookup ID, version, body, own, expires, window, created}, signed by the pin's key
pad(x)    = length as 4 bytes ‖ x ‖ zeros to a multiple of 512
```

The instance stores the grant under its lookup ID. `seal` uses random nonces. The CLI and
git send only the lookup ID; a browser or curl sends the token, in the path, and the
instance derives and opens for that request.

**Must guarantee.** The database gives nothing without tokens. A grant's padded size does
not say whether it is for the whole pin or a path. A grant cannot be moved to another pin,
instance or lookup ID, or made last longer.

`expires`, `window` and revocation are the *instance's* to enforce. They are not
cryptographic: whoever unwrapped the key keeps it (section 4).

## 4. Re-keying

**Built** (`rekey.rs`, vectors `rule_epochs`). Raising the `epoch` in a path's entry changes
the key of that node and all below it. Everything below is sealed again and grants at or
below it are revoked. Epochs that a deleted path had are kept in the owner's sealed note,
at most 200, so that a path made again does not start with an old key.

**Must guarantee.** A key kept from before opens nothing sealed after. It does not promise
anything for versions already published, for a key of a folder above, or for unchanged
siblings.

**Look at:** whether an epoch can ever go back. It is carried in the sealed note of the
latest version. A client that builds on an older version than the newest is refused by the
instance (`409`), so a lying instance is needed: one that shows the owner's *new* device an
old but signed version makes that device publish with the old epoch. The CLI remembers the
highest sequence it has seen; a new device has seen none.

**Since session 10** the list of raised epochs is in the head record, sealed for the owner, and
holds for every branch: a client raises whatever tree it builds on before it adds to it. A head
names the head it replaces, so two writers cannot both build on the same list.

## 4a. Names of branches and tags

**Built** (`names.rs`, vectors in `vectors.rs`; SPEC.md, "The head record's names"):

```
names key    = HKDF(root key, "kunai/v3/names")
handle(name) = HKDF(root key, "kunai/v3/ref/<full ref name>")[0..16]
sealed       = seal(names key,   AD "kunai/v3/names"     ‖ pin, pad({default, refs: [{name, id, tags, what}]}))
own          = seal(owner's key, AD "kunai/v3/names-own" ‖ pin, pad({rekeyed}))
head record  = {…, names: {replaces, last, epoch, refs: [[handle, version]], kept, sealed, own}}, signed by the pin's key
```

`seal` uses random nonces, one for each head. The handles and the versions beside them are public. The grant of a link that
follows a name holds that handle and that name, sealed under the token.

**Must guarantee.** Nobody without the root key learns a name, or can test a guess of one. The
holder of a folder's key, or of a link, learns the one name their link follows and no other. No
name's version is chosen by anyone but the holder of the pin's signing key.

**It shows** to anyone: how many names there are, which version each points at, and that a handle
is the same one as in the head before. So one sees that *a* name moved, how often, and when.

**Look at:** a ref name is up to 1,024 bytes and goes into HKDF's `info` as it is, after a fixed
label. No other label under the root key begins with `kunai/v3/ref/`.

## 5. The passkey keychain

**Built** (`keychain.rs`, vectors in its tests):

```
prf       = the passkey's PRF output for the fixed salt "kunai/v1/keychain", 32 bytes
wrap key  = HKDF(prf, "kunai/v1/keychain/wrap")
auth key  = Ed25519 from HKDF(prf, "kunai/v1/keychain/auth")
data      = seal(wrap key, AD "kunai/v1/keychain" ‖ credential ID, {schema: 3, seed})
```

The instance stores `data` and the public auth key under the credential ID from the first
write on, and takes later reads and writes only with a signature by that key over a time
(five minutes) and, for a write, the version it replaces.

**Must guarantee.** The instance's database does not give the seed. Nobody without the
passkey can replace or fetch the keychain. Whoever holds the seed can delete a keychain that was
tied to the account: `passkey-add`, signed by the account key over the credential ID's CID and by the passkey over the
request, ties it; `passkey-remove`, signed by the account key, deletes it. Both are the
signed commands of section 6 with new names, and no new construction. The question to look at: the passkey's
part is the signature for a read, so a read signed within five minutes can stand as the consent to be tied.

**It does not** protect against the instance's own page, which is given the PRF output.
A read signed within the last five minutes can be sent again; it returns the same sealed
bytes. Whoever knew a credential ID before its first write could take its place; the ID is
random and first seen by the instance in that write.

## 6. The account pin

**Built** (`account.rs`). The list of a person's pins, their favorites, links they saved and
a profile are an ordinary sealed pin at a reserved index of their seed: `4294967295 - g` for
generation `g`, up to 256. Saved links are **other people's tokens**.

**Must guarantee.** The instance cannot tell it from another pin by its records, nor link it
to the person's account key. Only its `profile/` folder can be shared.

It is distinguishable by behaviour: it changes within seconds of the person's other pins,
from the same address. SPEC.md says so.

## 7. Signatures

One Ed25519 key per pin signs version, head, grant, command and claim records, each as
`label\0 ‖ canonical DAG-CBOR without the signature`, and IPNS records as IPNS prescribes
(`"ipns-signature:" ‖ data`). Labels are listed at the top of `records.rs`. A claim is
signed by the account key too, over the same bytes. Decoding is strict: what does not
encode back to the same bytes is refused.

Commands carry the instance's origin and a time within five minutes. Those that change
something are refused the second time: a removal has nothing left to remove, a grant is
unique, and claims are remembered (D242).

## 8. Compression inside the seal

Session 12. SPEC.md, "Compression"; `squeeze.rs`; vectors `layout_4_blocks`, checked by `vectors/check_v4.py`.

**Built.** `P` is the text of a file block, or the CBOR entries of a folder. `Z = 0x01 ‖ zstd(P)`, one frame, a fixed
level and a fixed public dictionary. (From 256 KiB on, `P` is first tried at the fastest level, and counts as not compressible if that finds nothing.) If `|Z| < |P|`, the block is `seal_det(K, "kunai/v4/file" ‖ pin, Z)` (or `tree`),
else `seal_det(K, "kunai/v2/file" ‖ pin, P)` as always. The nonce is over `Z`, not `P`. A reader tries the `v4` label,
then the `v2` one; it opens at most one of them, but for a forgery.

**Must guarantee.** What section 1 does, but for one thing given up on purpose: the size of the block is now a
function of the content. Which of the two labels a block has must not show. Equal texts must still give equal blocks.

**What we considered.** Commitment: the block commits to `(K, label, Z)`, and `Z` opens to one `P` with one decompressor.
Zstandard has many frames for one text, so an owner can make several blocks for one `P`; they could do so before with
chunk lists of old shapes, and nothing relies on the reverse. The git blob ID in the entry, over `P`, is checked where it was.
A reader that knows the size of `P` tries one label for a block of `|P| + 40` bytes, `v2`. Others try both, which takes longer for a `v2` block than for a `v4` one: whoever can time a reader learns which it was. The
server opens blocks only for share links, whose tokens it holds then, so this is about somebody timing downloads through a link they can read.

**For the reviewer.**

- Is the list of what an attacker needs for the size attack ([threat-model.md](threat-model.md#compression)) complete? Is there a way
  through the *names* in a folder, or through a repository where strangers' contributions are merged, that needs fewer versions than we say?
- On by default, with a switch for each pin: is that the right default? Would padding sizes to steps be worth its cost?
- Does the two-label trial, with a decompressor behind the first, give an oracle of any kind to somebody who can make a reader open chosen blocks under a key they do not hold?

## 9. Where a large file is cut

Session 12. SPEC.md, "Cutting"; `cut.rs`; vectors `layout_4_cuts`, with a second implementation in `check_v4.py`.

**Built.** With `F` the file's node key (section 2):

```
T  = HKDF(F, "kunai/v4/cut/table"), 2048 bytes: 256 words of 64 bits
C  = HKDF(F, "kunai/v4/cut/key")
h  = 2h + T[byte]  mod 2^64            a rolling hash of the last 64 bytes
where h < 2^56, at position p:   r = HChaCha20(C, h ‖ 0^8)
     rank = r[0..8]      place = p + (r[8..12] mod 2^18)
a piece ends at the place of the lowest rank between 512 KiB and 1 MiB from its start
```

The sizes of the pieces are sealed in the piece list (`"kunai/v4/pieces"`). For pieces that do not compress, the
sizes of the blocks show them all the same.

**Must guarantee.** Somebody who has a file, or can choose it, but not `F`, cannot tell from the sizes of the pieces
whether a pin holds that file, beyond what its total size says. And they learn nothing of `F` or of other keys.

**What we considered.** The rolling hash alone is linear: a cut directly at `p` says that the top 8 bits of a known
sum of table words are zero, and some hundred cuts of known files give the table (known attacks on content-defined
chunking work so). Hence the last step: a place is `p` plus a pseudorandom distance of up to 256 KiB, about a thousand times
the distance between candidates, and which candidate wins is pseudorandom. We believe that with HChaCha20 as a pseudorandom function a cut
is as good as uniform in its window, as long as the 64-byte windows of the candidates differ. Where a file repeats, equal
windows give equal distances, and the cuts repeat with it.

`F` has six uses now, all by HKDF with different labels: sealing key, tag, metadata key (root only), children, `T`, `C`.

**For the reviewer.**

- Is "as good as uniform" right, and with what advantage, for one file, and for many versions of a file that the attacker chooses?
- Files that are crafted so that few or no candidates occur, or one winner always does, need the table. Can it be learnt by an attacker
  who chooses content and sees sizes over many versions, through the *presence* of candidates and not their places?
- `h` has 64 bits and only its values under `2^56` reach the function. Does the reuse of `C` over all of a file's versions matter?
- HChaCha20 is used as a pseudorandom function with 256 bits out, as XChaCha20 does. Is reading only 12 of its bytes, one part modulo a power of two, beyond question?

## Questions we could not answer

1. Is there a reduction, or an attack, for `K` as the key of both XChaCha20-Poly1305 and
   HMAC-SHA256 (section 1)?
2. Is checking the nonce on opening enough for key commitment at a level worth claiming, and
   does the order (open, then check) matter anywhere? The text is not released before the
   check, but a file of many chunks is written chunk by chunk.
3. `enc.meta` and grant bodies have random nonces and do not commit. We believe that nothing
   follows: a second root key would have to open the content too, which does commit. Is that
   right for a version whose tree is *empty*?
4. Does an 8-byte public tag, `HKDF` of a node key, help an attacker who can guess names but
   has no key? We think not, since the parent's key is unknown to them.
5. Is a chain of up to 512 HKDFs, each with extract and expand and no salt, sound as a tree of
   pseudorandom functions, given that names are chosen by an attacker who may hold sibling keys?
6. One Ed25519 key signs for two protocols (ours and IPNS). Is separation by prefix enough,
   when IPNS's prefix is not ours to change?
7. Should random nonces become synthetic ones at the next format change?
8. What should a design with seed rotation look like, given that the pin's ID *is* a key
   derived from the seed? [design-rotation.md](design-rotation.md) is our proposal, with its own list of what to check.

9. Is a 16-byte `HKDF` output of the root key enough as a public handle for a ref name, given that names like
   `refs/heads/main` are guessed at once, and that the same handle stays until the pin is re-keyed?

## Since session 11

Session 12 made two additions to what is sealed: compression (section 8) and keyed piece boundaries (section 9). Nothing that existed is sealed, signed or derived differently.

## Since session 10

Session 11 changed no construction and no record. Three things beside them use cryptography and are worth an hour:

- **The recovery phrase** is BIP 39's encoding of the 32 bytes of the seed (24 words, 8 bits of SHA-256), without its PBKDF2 step: the words are the seed (`kunai-core/src/phrase.rs`, D299).
- **The seed at rest in a browser** is sealed with WebCrypto's AES-GCM under a key that is not extractable; a new random nonce each time (`static/kunai.js`, D296). [What it stops](threat-model.md#the-seed-in-the-browsers-storage).
- **Releases** are signed in OpenSSH's format, Ed25519 over SHA-512, namespace `kunai-release`; the CLI checks that itself (D294).

## Reproducing

```bash
cargo test -p kunai-core          # vectors, hostile input
scripts/verify.sh 1               # the second implementation, and WebAssembly
scripts/fuzz.sh 600 signed heads names grants keychain tree
```
