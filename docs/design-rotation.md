# Design: changing a seed, and a key that writes one pin

A design and no code. It says what the two features need from the formats, what the outside
reviewer should check, and what they cost. Neither feature is built: the review of the
cryptography ([crypto-review-brief.md](crypto-review-brief.md)) comes first. Schema 4, the v1 candidate,
keeps room for both, so that they need no other format change.

**In short.** A pin's ID *is* a key derived from the seed. So a new seed means new pins, joined to
the old ones by a statement that both keys sign. To make that statement worth something against a
thief who has the seed, a second key that the thief does not have must be fixed *beforehand*. A key for an
agent that writes one pin needs no new format in its simplest form, and cannot be taken back
in that form; one that can be taken back needs a signed list of writers in the head record.

## What is reserved, and what is left to build

Schema 4 ([SPEC.md](../SPEC.md#rules-for-additions)) gives every signed record a map `ext` and a list `crit`. Three names are reserved. Nobody writes them, and today's kunai
refuses a pin that has one, with `needs_newer_kunai`.

| Name | Where it will be | For | After the review |
| --- | --- | --- | --- |
| `rc` | `ext` of version 1 and of each head, and in `crit` | The commitment to a recovery key (part 1) | The recovery secret, setup, the check that it never changes |
| `moves` | `ext` of a head, and in `crit` | A pin that has moved to another key (part 1), and the changes of writers since the last owner-signed head (part 2) | The move record, the claim by two account keys, following a move in every client |
| `writers` | `ext` of a head, and in `crit` | Who else may write (part 2, step 2) | The list, its rules in every reader, sealing the root key to a writer |

Each has to be in `crit`: a reader that did not know of it would show a pin as current that has moved, or take a writer's version for a forged one. That also means that such a pin cannot be read by
a kunai from before, which is right for these three.

**What is built is the agent's seed** (`kunai key agent`, [SPEC.md](../SPEC.md#agent-seeds)). It is for an agent that makes pins of its own. It is not part 2: it gives no access to a pin of the owner's, and it cannot be taken back.

## What a seed gives

Everything follows from it by HKDF: per pin a signing key (`pin/<index>`), root keys (`enc/<index>/<epoch>`), the
owner's note key (`own/<index>`); and one account key (`profile`). Nothing leads back, or from one pin to
another. Three facts shape all that follows:

1. **The IPNS name is the pin's public key.** Whoever has the old key can sign a newer record for the old name for ever.
   No statement of ours stops that on the IPFS network.
2. **Sealed blocks are bound to the pin.** The pin's public key is in the associated data and in every node
   key. Blocks cannot move to another pin without being sealed again.
3. **Whoever had the seed has read everything, and may have kept the keys.** Rotation protects what is written
   afterwards and who may write it. It takes back nothing.

## Part 1: changing the seed

### Two situations

| | Has the old seed | What a rotation must do |
| --- | --- | --- |
| **Hygiene**: a laptop is sold, a colleague leaves | Only the owner, perhaps others later | Move everything; the old seed stops mattering |
| **Theft** | The owner *and* a thief, now | The same, and a reader has to be able to tell the owner's successor from the thief's |

The first needs only a statement signed by the old key and the new. The second cannot be solved by anything the seed itself signs,
because the thief signs just as well. It needs something fixed before the theft.

### The records

**A recovery key, fixed in advance.** Beside the seed there is a recovery secret `R` that is made at the same
time, printed, and never stored on a device or at an instance. For each pin `r_i = Ed25519(HKDF(R, "kunai/v4/recover/" ‖ pin))`. The
pin's version 1 and each head carry its *commitment* `rc = SHA-256("kunai/v4/recover-commit" ‖ pin ‖ r_i.public)`.

- Per pin, so that commitments do not tie a person's pins together.
- Making a pin needs `r_i.public` while `R` is in a drawer. Either `R` gives a batch of commitments at setup (1,000 are
  32 kB, kept with the seed and used in order; pins then have a number and not a name in the derivation), or public keys are derived without the
  secret by key blinding, as Tor's onion services do. The first is dull and is what this design takes.
- A head may never change `rc`, and every reader who has seen one checks that. A pin from before has none.

**The move.** A record in the old pin's place, `{from, to, at, epoch, why, recover, sig_from, sig_to, sig_r}`:

| Field | Meaning |
| --- | --- |
| `from`, `to` | The two pins' public keys |
| `at` | The CID of the last head of `from` that its owner stands behind. What came after is not theirs |
| `why` | `moved` or `stolen`. A client words its warning by it |
| `recover` | `r_i.public`, or null when the pin has no commitment |
| `sig_from`, `sig_to` | Both keys over all other fields, under a label of their own. `to` signs so that nobody is given a pin they did not ask for |
| `sig_r` | The recovery key over the same bytes. Required exactly when `from` has an `rc`, which it must match |

**Rules for readers and instances.**

- A pin with an `rc` moves only with `sig_r`. The seed alone moves nothing: the thief cannot, and the owner can at any time later.
- A pin without one moves with `sig_from`, and the first move an instance or a client has seen counts. A second is shown as a conflict, not followed. This is
  hygiene and not protection, and the app has to say so.
- After a move the instance refuses heads for `from`, answers its address with the move, and goes on serving versions up to `at`. A client that follows a pin keeps the move, as it keeps
  the highest `seq` it has seen, and follows `to` after asking its user once.
- **On IPFS alone** the thief can still publish a newer IPNS record for the old name. A client that has the move ignores it. One that has never seen the move
  is fooled. The move's CID goes into the last head of `from` and its IPNS value, which helps as long as the thief does nothing. There is no better answer while the
  name is a key; a name that is a hash of a signed *first* record (as in did:plc or KERI) is the other design, and a new protocol.

### What moves, and how

| | How | What is lost |
| --- | --- | --- |
| **Contents** | Every version is opened with the old root keys and sealed under the new pin's. Git IDs cover plaintext, so commits, signed tags and clones keep their IDs | Version CIDs and permanent addresses change. Old ones keep opening the old versions where those are still stored |
| **History** | Version records are signed again, with the same numbers and the new CIDs of their parents | Nothing. An option takes the tips alone |
| **Share links** | End. A token is not kept by its owner's client, so nobody can wrap the new key for it | Every link has to be made and sent again. This is what users will feel |
| **The account pin** | A new one under the new seed: list, favorites, saved links, profile | Nothing. The saved links are other people's tokens and should be taken as known to the thief: the app names their owners |
| **Passkeys** | Each has to be used once, since only it can wrap the new seed. Those not used are removed from the instance | |
| **Account and plan** | The account key changes, so a claim signed by both account keys moves plan, usage and claims in one request | |
| **CLI and other devices** | Get the new seed as they got the first: phrase, key file, passkey | |

A move is made pin by pin, and each step can be repeated: stage the new pin, publish it, publish the move, end the links, and only then
remove the old pin if the owner wants that. A run that is cut goes on where it was, because the new blocks are found by `have`.

### What it costs

From [performance.md](performance.md), on one 4-core machine:

- *Work.* Re-sealing is an import: about 3 to 4 ms a commit (flask, 5,607 commits: 20 s), and about 17 s for a file of 1 GiB. Reading it first costs a clone, 5 s and 40 s.
- *Storage.* The same bytes again (flask: 198 MiB) until the old pin is removed. The plan must allow both for a while.
- *Bandwidth.* All of it down and up, once. Nothing can be reused, by fact 2.
- *Format.* One new record, one new claim, and `rc` and `moves` in `ext`, named in `crit`. No new schema. A kunai that does not know them refuses the pin with "made by a newer
  kunai", which is the right thing.
- *Product.* A second secret that people have to print and not lose. Many will not. The honest default is to offer it with the recovery phrase and to
  accept "no", which leaves them where everybody is today.

### What was considered and left out

- **Certificates: the pin's key signs "from now on my versions are signed by K2".** Keeps the ID, the links and every block. It does not help
  after a theft: the old key can sign another certificate, and always the IPNS record. It is right for part 2, not here.
- **Shamir shares or social recovery.** They protect `R`, not the format, and can be added for whoever wants them.
- **Letting the instance decide** (a password, a mail). It would make the operator able to take pins, which nothing in kunai allows.

## Part 2: a key that writes one pin and nothing else

An agent should be able to push to one repository without holding the seed.

### Step 1: a pin's own keys, with no change to any format

What a client needs to write pin `i` are three derived values: the pin's signing key, the root keys of the epochs it has, and
the owner's note key. HKDF does not lead back, so a file with those three opens and writes pin `i` and says nothing about any other pin or
the account. Only the *key file* is new: `kunai-pin-v1:…`, which the secret scanner has to know as it knows a seed.

| It can | It cannot |
| --- | --- |
| Read, push, move every branch, make and end links | Touch another pin, the account, the plan, the list of pins |
| Unpin versions and the whole pin | Re-key: the next root key comes from the seed |
| Sign as the pin for ever | Be taken back |

That last cell is the price. "Take the agent's key back" is then part 1 for that one pin, or a new pin. A re-key by the owner still locks the holder out of *reading* what
comes later, but not out of signing: they could publish versions under older keys, which the owner's clients would show as damaged.
The instance can help without a format: the owner's *account key* signs "refuse this pin's key", as the operator's `block` does now. That is worth having at once,
and is a rule of one instance and no more.

### Step 2: writers who can be taken back

Session 10's report names three things tied to one key today: signing, order and reading. Each needs an answer.

**Signing.** The head gets `writers` in `ext`, a list the pin's own key signs: `[{key, may, handles, until}]`.

- `key`: the writer's Ed25519 public key, made by the writer and for this pin alone.
- `may`: `push` (new versions, fast-forward moves), `force`, `create`, `delete`. Never `rekey`, `prune`, `unpin`, links or `writers` itself.
- `handles`: the names it may move, by their 16-byte handles, or null for all. The server can enforce a rule about a branch without learning its name; the
  writer is given the names themselves, sealed to it.
- `until`: Unix time, required. An agent's key that nobody remembers runs out.

A version signed by a writer has `by: <its key>` and that key's signature. A reader accepts it if the newest *owner-signed* head it descends from lists that key for
that name. The commit's author stays what git says; `by` says whose key it was.

**Order.** `replaces` makes any two writers take turns, and a move is already "this name from A to B". A writer signs a *move* and not a head: `{pin, by, after, moves, versions,
sealed}`, where `after` is the CID of the head or move before it. The pin's state is then its last owner-signed head and the moves after it, each checked by every reader in turn. The owner's next push folds them
into a new head.

- The IPNS record can only be signed by the pin's key. So on IPFS the pin stands at the last owner-signed head until the owner's device has been online. The
  instance shows the moves at once. A stranger reading from IPFS alone sees an older, correct state; the app says "3 changes by *agent* not yet countersigned".
- The instance could withhold a move, and nobody would notice until the owner compares. That is as today: it can also withhold a head.
- Not taken: giving the agent IPNS records signed in advance. They would have to name heads that do not exist yet.

**Reading.** A writer builds trees, so it needs the keys of the paths it changes and of the directories above them, up to the root's entries. Two sizes:

- *The whole pin*: the root key, sealed to the writer's X25519 key in the head. Simple. This is the one to build.
- *One folder*: the writer sends the new subtree, and somebody who has the root key has to rebuild the directories above. That is the owner's device again, or a format in which a
  parent names a child without sealing its git ID. Left for later; an agent that may write one folder gets a pin of its own, and a submodule.

**Taking it back** is one owner-signed head without the entry, and a re-key in the same request, since the writer has the root key. Moves the writer signed
before that head and that it does not contain are refused from then on. What it pushed stays, marked as its own.

### What it costs

- *Step 1*: no format, a key file, one signed command for the instance. A few days with tests.
- *Step 2*: `writers` and `moves` in the head's `ext`, a new record, a new field in versions' `ext`, new checks in every reader (core, browser, CLI, server), `reindex` and `fsck` that replay moves, and a second key type (X25519) and
  construction (sealing to a public key) which kunai does not have today. Reading costs one record and one signature check per move since the last head; the owner's
  next push makes that zero again. Moves have to be capped (say 1,000) so that an agent cannot make a pin slow to open.
- The threat model changes. "Every version is signed by the pin's key" becomes "by a key the pin's key named at that time". Every sentence of the product that says *only you* has to be read again.

## For the outside reviewer

1. Is the commitment `rc` enough against a thief who can publish *before* the owner's first head that carries it? (Pins from before have no `rc`, and the thief can add one.
   The proposal is that an `rc` may only be added in version 1.)
2. Is a batch of commitments at setup really better than key blinding, given that the batch sits beside the seed and tells its thief which commitments are one person's?
3. Can a move be used as anything else, or anything else as a move? It is the first record signed by three keys. (Labels, and the key's role inside the signed bytes.)
4. Does a pin's own key file (step 1) leak more than the pin? We rely on HKDF outputs with different `info` being independent.
5. Is "listed in the newest owner-signed head that this version descends from" well defined with merges, and can a removed writer get an old branch in by a merge? This is the question
   that worries us most.
6. Sealing the root key to a writer: HPKE (RFC 9180) as it is, with the pin and the epoch in `info`? We would rather not make up another construction.
7. The thief's race on IPNS (part 1): is there any reader rule that helps one who has never seen the move?

## Order of work

1. Step 1 of part 2: useful at once, and no format.
2. The review of protocol 2 with schema 4, with these questions. Then the freeze as v1.
3. Seed rotation, then writers, each as an addition by the names reserved above.
