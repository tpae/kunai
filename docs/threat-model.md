# Threat model

Who might attack kunai, what each of them can do today, and what kunai promises
against each. It describes the code as it is. What is missing is listed as
missing; [production-readiness.md](production-readiness.md) says how bad each gap
is.

## What is protected

| | Where it is | Who can open it |
| --- | --- | --- |
| **The seed** | The browser's IndexedDB, sealed under a key that the browser holds and does not hand out, or a key file (mode 0600), or `KUNAI_SEED`; sealed under a passkey on the instance if the user added one | Whoever holds it owns every pin made with it, for ever. There is no rotation. The recovery phrase is the same seed as 24 words: whoever reads the paper has it |
| **A path's key** | Derived from the seed; wrapped in a grant for each share link | Whoever has a link's token and can ask the instance for the grant |
| **A link's token** | In the link. Nowhere else but in the visitor's history, and in `.git/config` of a clone by link | Whoever sees the link |
| **Contents, names, titles, commits** | Sealed blocks, readable by anyone, on the instance, its CDN and any IPFS node that fetched them | Holders of a key for that path |
| **Names of branches and tags** | Sealed in the signed head record, which anyone can read; beside it, in the clear, a handle for each name with the version it points at | Holders of the key of the whole pin. A link shows the one name it follows. Anyone sees how many names there are and which versions they point at |

## In one table

| Attacker | Can read | Can change | Can stop |
| --- | --- | --- | --- |
| A stranger | Ciphertext and its shape | Nothing | Their own address's share of the instance |
| A reader with a link | What the link covers, in later versions too | Nothing | Nothing |
| A former reader | What they kept, and later versions until the owner re-keys | Nothing | Nothing |
| Another user | As a stranger | Their own pins | As a stranger |
| A compromised CDN | Everything that passes through it: see below | Pages and scripts, **so the seed of whoever uses the app through it** | Everything it carries |
| A compromised server | What share links open while they are used | Pages and scripts, **so the seed of whoever uses the app** | Everything |
| The operator | As a compromised server, if they choose to | The same | Everything |

## The browser: the server serves the code that handles the seed

This is the largest trust in kunai, and no cryptography in it removes it.

The web app is JavaScript and WebAssembly that the instance sends on each visit.
That code opens the seed from the browser's storage, seals, signs and opens. An instance that
sends other code gets the seed, and with it every pin of that person, past and
future. So does whoever can change an answer on the way: a CDN that terminates TLS,
or whoever holds the domain or its certificate.

What limits this today:

- The Content-Security-Policy allows scripts from the instance alone and
  connections to the instance and its block address, so a script injected *through a
  pin* neither runs nor has anywhere to send a seed. It does nothing against the
  instance itself.
- Markdown, HTML, SVG and images from a pin are never active content.
- The WebAssembly in the repository is byte-reproducible (`scripts/build-web.sh`), so
  anyone can check that it is what the source says.
- A release lists the SHA-256 of every file the app serves in a manifest, and the
  owner signs the manifest ([releases.md](releases.md)). `kunai check-app <instance>` fetches
  the manifest, every file and the pages, and says whether they are exactly a signed
  release, and which. The app shows its build under "More". **It shows what the server gave the
  machine that asked, when it asked.** A server that sends one person other code, or
  other code for an hour, is seen only by whoever asks from there and then. The build
  that the app shows is said by the app: other code can show any build it likes.
- Every script and WebAssembly file is loaded with its hash, and the policy header asks
  browsers to refuse a script without one (`Integrity-Policy`, where a browser knows it). This
  stops a file that was changed *on its own*: a broken cache, a CDN that serves an old or
  altered file, a mix of two builds. It does nothing against whoever can change the page,
  because the hashes are in the page.
- Trusted Types: text becomes HTML or a worker's address in four places of the app's own code
  and nowhere else, where a browser knows them.

What does not exist: signed pages, a browser extension that pins the code,
notification when the code changes. **Whoever cannot accept trusting the instance
at every visit should use the CLI**, which has its own copy of the code and treats
the instance as an untrusted store. The CLI and the browser share one seed, so a
seed used once in the browser has been trusted to the instance.

The passkey does not change this. It keeps the seed from being *lost*, and from a
thief of the instance's database; the page that asks for the passkey is the
instance's page.

### The seed in the browser's storage

The seed lies in IndexedDB, sealed with AES-GCM under a key made by WebCrypto that is
marked not extractable. One made by an older build is sealed at the next visit.

**What this stops:** a copy of the storage that has the sealed seed and not the browser's key:
a script or an extension that dumps values to JSON or text, a tool that reads the database for strings,
a support bundle. No JavaScript can read the key's bytes, so what leaves the browser as data is of no use elsewhere.

**What it does not stop:**

- *Script running in the page.* It asks the browser to open the seed, as the app does, and has it. A changed app, too.
- *A copy of the whole browser profile.* The browser keeps the key on the same disk, and guards it as well or
  as badly as the rest of the profile. Opened in the same kind of browser, the copy has both.
- *Whoever sits at the unlocked browser.*
- *An instance at plain `http://` that is not localhost.* Browsers have no WebCrypto there, and the seed is stored as it is.

## A stranger

Has the public address and the source.

**Can:** publish, without an account; fetch any block, record, or IPNS record whose
name they know; see for a pin ID how many versions it has, when they were made and
their sealed sizes; walk the shape of its tree (how many entries each folder has,
sealed sizes, which entries stayed the same, which chunks of one file are equal);
use their address's rate limits, and those for pins without an account ([plans.md](plans.md)); report a link they
have, which hands its token to the operator; see that a pin or link was removed by the instance.

**Cannot:** open anything; list pins or links (there is no such route); guess a token
(256 bits) or probe for one quickly (misses have their own limit); tell a link that
ended from one that never was; publish to a pin they have no key for; replay somebody's
request (signed requests name the instance and a time within five minutes, and what a
replay could change is refused once used); learn from the instance whether another pin
has a block they hold.

**Kunai promises** that contents, names and titles stay sealed, that input from a
stranger ends in an answer and not a crash (fuzzing and a compiler rule against
panics, see [fuzzing.md](fuzzing.md)), and that one address cannot take all the
memory, connections or streams. It does **not** promise anything against many
addresses at once: there is no protection from a distributed flood of requests but the CDN's.
Against a flood of *pins* an operator can ask for proof of work (`KUNAI_WORK_BITS`), which costs a script
something and a rented machine little.

## A reader with a link

Has a token.

**Can:** read what the link covers, now and in later versions, until it ends or is
revoked; unwrap and keep the path's key; pass either on. For a link to one path,
count the siblings on the way and see their sealed sizes.

**Cannot:** open or name anything above or beside the path; learn the pin's title from
a link to a path; write; extend the link; learn who else has one.

**Kunai promises** that what they are shown was signed by the pin's key, and that the
owner cannot show two readers different contents under one version: a block's nonce
commits to its key and text, and readers check it (D244). It does not promise that
there is no newer version, only that a client never goes back behind one it has seen.

A link opened in a browser sends its token to the instance, which decrypts in memory
to draw the page. `kunai get` and `git clone` send only a lookup ID made from it.

## A former reader

Had a link that ended, or was revoked.

**Can:** keep what they read. If they unwrapped the key and kept it, open that path in
*later versions* too, by fetching ciphertext that anyone can fetch, until the owner
re-keys the path. After that, still open the versions from before.

**Kunai promises** that a link that ended answers as if it never existed, and that
re-keying locks a kept key out of everything sealed after it. Both the app and the CLI
say what re-keying does not do. Revoking alone does not lock out a kept key.

## Another user

A stranger with pins and perhaps an account on the same instance.

**Can:** what a stranger can. Fill their own plan. Link a pin to their account only with
both keys' signatures.

**Cannot:** claim a pin that is not theirs; release or refer to another pin's blocks (a
block another pin has reads as missing); learn which pins belong to one person.

Signing in on a shared computer leaves the seed in that browser profile until the
person signs out.

## A compromised CDN

Two places with different power:

- **In front of the block address:** sees and can withhold ciphertext and signed
  records. What it changes is refused, by hash and signature. It learns which address
  fetches which blocks.
- **In front of the instance, terminating TLS:** sees tokens of links opened in a
  browser, and can replace the app's code. It is then a compromised server in all but
  the database. It can also forge the client address in its header, for rate limits.

**Kunai promises** the CLI and git the same as against a stranger, in both places.
To browsers it promises nothing against the second.

An answer to a share link is `no-store`. A removed block is deleted from the store and
then purged from the CDN; a purge that fails is kept and tried again, and a CDN that
ignores purges goes on serving ciphertext.

## A compromised server

Someone runs code as kunai-server, or has its disk.

**With the credentials of the replica's bucket** ([Litestream](self-hosting.md#losing-the-disk-loses-seconds)): the index of the last day, so the same as below but for the blocks, which are in another bucket.

**With the disk alone:** the links in open reports, with their tokens, and so what those links
open, until each report is closed; ciphertext and records; grants, which open nothing without a
token; sealed keychains, and which of them are for one account key; the index: pin IDs, sizes, times, which pins an account
claimed, when a link was last used. No seed, token, name or content. Client addresses
are not stored. Rate limits keep them in memory. The canary's key is new for each run and only in memory; it opens the canary's own pin.

**Running code as the server, in addition:** the token of every link while a browser
opens it, and so what it covers; new code for the app, and so seeds; withholding,
refusing or deleting anything; serving an old but signed version as the newest to a
client that has not seen a newer one; ending links, or keeping revoked ones alive.

**It cannot** forge a version, a head or a grant; open what no link covers and no
browser opened; make the CLI go back behind a version it has seen; make the CLI send
the seed or a token.

**Recovery:** [runbook-compromise.md](runbook-compromise.md). Seeds used in the browser
while the server was compromised must be taken as known, and since a seed cannot be
rotated, their owners have to publish again with new ones.

## The operator

An operator who only uses the commands reads what a report hands them and nothing else: a
report holds a link that whoever sent it could open anyway. A block names a key, and `owned` the pins
claimed to one account; pins that nobody claimed cannot be tied to each other.

Everything of the compromised server, in the open: the operator chooses the code, the
plans, the denylist and what to remove. The operator's address (`KUNAI_OPERATOR_BIND`)
has **no password**; whoever can reach it is the operator, which is why it must be a
loopback or private address. It refuses requests under a name with a dot, so a web page
cannot reach it through the operator's browser. A stolen shell on the box, or the block
store's or Cloudflare's credentials, are the operator's powers in part or whole:
[runbook-operator-key.md](runbook-operator-key.md).

**Kunai promises** a visitor that the server as published logs no token, path, seed or
client address. It cannot promise that an operator runs that server.

## Limits that hold for everyone

- **Keys in memory.** Seeds, node keys and tokens are overwritten when dropped
  (`zeroize`) and compared in constant time. Copies that the compiler makes when it
  moves a value are not, and JavaScript and WebAssembly memory cannot be wiped at all.
  A core dump or swap file of a machine in use may hold keys.
- **Traffic.** Who fetches which blocks, and when, shows to whoever carries the
  traffic. An owner who writes to several pins from one address links them.
- **Sizes.** File sizes show to the byte (sealed size less 40). Only grants are padded.
- **IPFS.** Once a node elsewhere has fetched a block, no removal reaches it.
- **Availability.** One server, one database file. See [scaling.md](scaling.md).
- **SHA-1.** Git object IDs are SHA-1. Kunai never relies on them for integrity: every
  block is named by SHA-256 and signed. A clone is as strong as git itself.
