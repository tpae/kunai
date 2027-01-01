# Threat model

Who might attack kunai, what each of them can do today, and what kunai promises
against each. It describes the code as it is. What is missing is listed as
missing, here and under [Known limitations](#known-limitations).

## What is protected

| | Where it is | Who can open it |
| --- | --- | --- |
| **The seed** | The browser's IndexedDB, sealed under a key that the browser holds and does not hand out, or a key file (mode 0600), or `KUNAI_SEED`; sealed under a passkey on the instance if the user added one | Whoever holds it owns every pin made with it, for ever. There is no rotation. The recovery phrase is the same seed as 24 words: whoever reads the paper has it |
| **An agent's seed** | A file that its owner made for it, and whatever the agent's machine does with it. Derived from the owner's seed | Whoever holds it owns every pin made with it. The owner can always derive it again |
| **A path's key** | Derived from the seed; wrapped in a grant for each share link | Whoever has a link's token and can ask the instance for the grant |
| **A link's token** | In the link. Nowhere else but in the visitor's history, and in `.git/config` of a clone by link | Whoever sees the link |
| **Contents, names, titles, commits** | Sealed blocks, readable by anyone, on the instance, its CDN and any IPFS node that fetched them | Holders of a key for that path |
| **Names of branches and tags** | Sealed in the signed head record, which anyone can read; beside it, in the clear, a handle for each name with the version it points at | Holders of the key of the whole pin. A link shows the one name it follows. Anyone sees how many names there are and which versions they point at |
| **What a pin was forked from, its sources, where its proofs are** | Sealed in the version's metadata and the head record; the origin of a fork also in links to one path | Holders of the key of the whole pin; the origin also whoever has such a link |

## In one table

| Attacker | Can read | Can change | Can stop |
| --- | --- | --- | --- |
| A stranger | Ciphertext and its shape | Nothing | Their own address's share of the instance |
| A reader with a link | What the link covers, in later versions too | Nothing | Nothing |
| An agent with an agent seed | Its own pins | Its own pins, for ever | Its own pins |
| A calendar | A hash that opens nothing | Nothing | Its own proofs |
| A header source | A block height | Nothing | A check, until another source is asked |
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
  release's attestation covers it ([releases.md](releases.md)). `kunai check-app <instance>`
  fetches the instance's manifest, every file and the pages, holds them against the release
  of that version on GitHub, and says whether they are exactly that. The app shows its build at the foot of the account page. **It shows what the server gave the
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

### What the browser's storage says beside the seed

`localStorage` has `kunai-key` (`only` or `kept`) while this browser holds a key, and `kunai-rows`, one digit: how many rows the
list of pins had, 9 at the most. The page reads them before it is painted, so that an owner does not first see a stranger's page. Whoever can
read the storage learns that there is a key and roughly how many pins it has, which the sealed seed in IndexedDB and the size of the
account's records beside it say already. No name, address, link or key is in them. Signing out removes both, and the next person on the device gets the page
that everybody gets; `tests/browser/key.cjs` compares the two. A flag set by hand shows empty outlines and then the same
"private" page. It opens nothing.

When one page changes to the next, the browser holds a picture of the old bar and title until the new page has its own, for a second at
the most. It is in the browser's memory, never in storage, and only between two pages of this origin.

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
sealed sizes, which entries stayed the same, which pieces of one file are equal);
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
commits to its key and text, and readers check it. It does not promise that
there is no newer version, only that a client never goes back behind one it has seen.

A link opened in a browser or with plain HTTP sends its token to the instance, which decrypts in memory
to answer. `kunai get`, `kunai wait` and `git clone` send only a lookup ID made from it.

**A pin made in the browser has a link from the start**, so the instance could read it from then until the link ends or is turned
off. `kunai publish` makes no link unless it is told to. For something the instance must never be able to read, use that and share nothing.

**A fork** ([protocol.md](protocol.md#forks)). A link says whether its reader may make one. That is a permission and no barrier: whoever can read can copy, and somebody who writes their own
tool can leave out where the copy is from. What kunai's tools do is ask for the permission and write the origin down where every reader of the fork finds it. "Forked from" is the word of whoever made the
fork: a pin can name an origin it was never made from. The same holds for sources.

**Following a link** ([protocol.md](protocol.md#following-a-link)) shows the instance more than reading it once: that somebody waits, from which address and for how
long, and which version they had. By plain HTTP the token is in the server's memory for as long as the request is held, up to
`KUNAI_WAIT_MAX`; nothing that it opens is, until there is a new version. The tag of an answer names the version and, for a link to a
branch or tag, the hash of its name that the signed head shows to anyone; whoever sees a client's `If-None-Match` learns no more than from a version's CID. A reader
can hold requests open: each link, each address and all together have a cap, and half of the connections stay free for others.

## Whoever writes what an agent reads

An agent that is given a link reads text from a stranger, and a model may take a text for an order.

**Can:** write anything into a pin, its title and its file names, also something new after the agent has begun to follow the link.

**Kunai does** what a tool can: raw content is `text/plain`; `/agents.txt`, the skill file and the tools say that content is data; `kunai mcp` puts what a
share link opens between two lines with random bytes that the text cannot know; errors with a stranger's words in them too. The tools for writing take no switch that
gets around a warning about secrets. **It does not promise** that a model holds to that. What an agent may do after it has read a link is for its client and its user to limit.

**The tools run as the user.** `kunai mcp` listens on nothing: whoever starts it talks to it. It reads any file the user can when a tool is given its path, and
seals it into a pin that only the user's key opens, until a link is made. An agent with a shell does not need the tools for that, and can read the key file as any
program of the user can. The command line of a running program is visible to other users of the machine on most systems, so `kunai mcp` never puts a link there, and a person need not (`-`, `KUNAI_LINK`). The environment, where it goes instead, is readable by the same user and by root.

## Calendars and block explorers

Other parties that kunai speaks to for [timestamps](protocol.md#timestamps), when an owner stamps or shares, and when somebody checks a completed proof.

**A calendar learns** a hash that is different for every stamp, when it was sent, and the address it came from: the owner's machine, or the instance when it was asked to stamp. The hash opens nothing.
It is the version's digest hashed with 16 random bytes, so a calendar that also has the version's CID cannot tell that this version was stamped. It can once it has the proof, which holds those bytes: who can read the link can read the proof.
It never gets a name, a title, a pin ID, a link or a token. **It can** refuse, answer late, or promise and never deliver. **It cannot** make a proof that checks for something that did not exist by then.

**A block explorer learns** a block height and the address of whoever checks; and with `publish --after`, that somebody at this address wants the newest block. That is off unless asked for. One that lies is found by the second one. **Two that lie together** can make up a header, and with it a date: the work in a header is not checked. Whoever needs more than that sets a node of their own.

**What a completed proof shows** is that the pin's key had signed this exact version by then. It does not show who wrote the content, nor that nobody had it before: anybody can sign and stamp what they copied. `created` in a version is what its signer says.

**A stranger** who knows a pin's ID or a version's CID is not told whether it has a proof, which would say that it was shared. What they can see: a version that
names a block it was made after, which is in the clear, and that a pin's signed head grew by a step of its padding, which a name or a proof can each cause.

**A link holder** can have the proof of the version that their link shows, and with a link to the whole pin those of every version that the head names. So they learn when each was stamped,
and by which calendars.

**Asking about a source or an origin.** `kunai verify` and `kunai proof` ask the instance for the version records that a pin names as its sources or its origin. The instance sees one address
ask for two pins, one after the other, and may think that they have to do with each other. The app never asks. Nothing about it is stored.

**The instance** can withhold a proof or call a pending one completed in a header, on a page or in `/about`. `kunai proof` takes neither for an answer. A proof that somebody uploads is parsed within limits and refused if it names a calendar that is not on the list; no address in it is ever asked.

## A former reader

Had a link that ended, or was revoked.

**Can:** keep what they read. If they unwrapped the key and kept it, open that path in
*later versions* too, by fetching ciphertext that anyone can fetch, until the owner
re-keys the path. After that, still open the versions from before.

**Kunai promises** that a link that ended answers as if it never existed, and that
re-keying locks a kept key out of everything sealed after it. `kunai rekey` says what
it does not do. Revoking alone does not lock out a kept key.

## An agent with a seed of its own

Has a file made by `kunai key agent`, or its content ([protocol.md](protocol.md#agent-seeds)).

**Can:** everything with the pins made with that seed: read, change, share, remove them, sign as them for ever. Derive seeds for agents of its own. Pass the seed on.
Fill the plan of its own account, or of its address if it has none.

**Cannot:** find its owner's seed, or the seed or pins of another agent of that owner; read a pin of its owner without a link; learn from the seed that it is an agent's at all.

**This cannot be taken back.** The owner can open those pins too, re-key them, which shuts out who has links and *not* who has the seed, and stop handing the
seed out. To be rid of an agent for good, publish the content again as a pin of one's own and unpin the old one.

**The instance** is told nothing that ties the agent to its owner, and stores nothing that does. **It can guess** from traffic: an owner who runs `kunai pins --agent` asks for the
agent's account pin from their own address, close to asking for their own. The instance could always see so which pins one address asks about.

**On the owner's machine** the agent is only as far away as the system keeps it. One that runs as the same user can read the owner's key file, and an agent's seed is then no limit. Give the agent
its own user, container or machine, and its seed alone.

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

**Recovery:** [docs/operations/compromise.md](operations/compromise.md). Seeds used in the browser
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
[docs/operations/operator-key.md](operations/operator-key.md).

**Kunai promises** a visitor that the server as published logs no token, path, seed or
client address. It cannot promise that an operator runs that server.

## Two pins that belong together

Nothing the instance stores, logs or is sent says that one pin is a fork of another, or that one person or agent made both. The tests look for it in every table, log line and request
(`crates/kunai-cli/tests/forks.rs`, `seeds.rs`). What an instance that watches its traffic can still guess from:

- **Time and address.** A fork reads one pin and writes another within minutes, from one address.
- **Sizes.** The same files sealed under another key have the same sizes, or nearly so when large files are cut elsewhere. A folder of many files is recognizable by them.
- **A page for a fork.** When a browser or curl opens a share link of a fork, the server unseals the metadata to answer, and then holds "forked from" in memory with the title, for that answer.
- **An account.** Claiming two pins to one account ties them, as before. That is what a claim is.

## Limits that hold for everyone

- **Keys in memory.** Seeds, node keys and tokens are overwritten when dropped
  (`zeroize`) and compared in constant time. Copies that the compiler makes when it
  moves a value are not, and JavaScript and WebAssembly memory cannot be wiped at all.
  A core dump or swap file of a machine in use may hold keys.
- **Traffic.** Who fetches which blocks, and when, shows to whoever carries the
  traffic. An owner who writes to several pins from one address links them.
- **Which blocks belong together.** The app and the CLI ask the server for many blocks in one request
  (`POST /api/v1/blocks`), so it reads in one line what it could already put together from requests that came
  from one address within a moment. They do this only where the server is itself the block address: with one
  of its own (`KUNAI_BLOCK_URL`), the server still does not hear which blocks are read.
- **Sizes.** What a block takes when sealed shows to the byte. For a file stored without compression that is
  its size plus 40; for a compressed one it is the compressed size plus 41, which says less about its size and
  something about its content (next section). Only grants and the owner's notes are padded.
- **IPFS.** Once a node elsewhere has fetched a block, no removal reaches it.
- **Availability.** One server, one database file. See [performance.md](performance.md#what-one-server-carries).
- **SHA-1.** Git object IDs are SHA-1. Kunai never relies on them for integrity: every
  block is named by SHA-256 and signed. A clone is as strong as git itself.

## Compression

Since layout 4 ([protocol.md](protocol.md#compression)) a block's text is compressed before it is sealed. The sealed
size then depends on what the text says, not only on how long it is. The server, the CDN and any stranger who knows
a block's name see that size. This is what follows.

**Somebody who can write next to a secret can guess it.** If one block holds a secret and text that an attacker
chooses, the block gets smaller when the chosen text repeats the secret, or its beginning. By trying values and
watching sizes the secret can be guessed piece by piece (the attack on compressed web traffic known as CRIME and
BREACH). For kunai an attacker would need all of:

1. a way to get text of their choice into the *same block* as the secret: the same file (for a file over 1 MiB, the
   same piece), published by the owner. For example a log, a form's answers or a data export that a job publishes
   every hour. For names, the same folder: a contributor's file names are compressed with the other names in that folder;
2. many versions, each with another guess: at least tens for each byte of the secret, since one version gives one
   size. Zstandard's sizes also move with things other than the match, so in practice more;
3. the blocks' names and sizes, version by version. Whoever runs the instance or its CDN has them, as has anybody
   who knows the pin's ID;
4. nothing else in the block that changes between guesses, or enough versions to average it out.

Every block is compressed alone, so nothing leaks from one file into the size of another, nor from one pin into
another. Titles, commit messages, share links and the names of branches are not compressed. An account's own
pin, which lists an owner's pins, never is.

**What to do.** Turn it off for a pin whose files mix a secret with what others can write: `kunai publish
--no-compress`, or `kunai compression <pin> off` for one that exists. It counts for blocks made from then on and
is kept through re-keying. `KUNAI_COMPRESS=off` turns it off for every new pin a machine makes, those of a first
`git push` too. The switch is in the owner's sealed note. That a pin has it off is not written anywhere in the
clear, but can be seen to be likely when its text files are as large as text files are.

**What else sizes say.**

- How well a block compressed is a weak hint of its kind to somebody who knows, or can guess, how long the
  text is. Alone, the size of a compressed block does not say whether it is a small text or a large one that compressed well, or
  something that does not compress.
- The pieces of a large file are at most 1 MiB, and all but the last at least 512 KiB, before compression. A sealed
  piece under 512 KiB in the middle of a file shows that the file compresses; so it is probably text or a table, and no archive or video.
- When a file that was stored before layout 4 changes a little, its old block (not compressed) and its new one are
  both there: their two sizes show how well this file compresses.
- A known file at an unknown path: before, its exact size was visible; now its compressed size is, and since compression is
  the same for everybody, whoever has the file can compute that too. So neither better nor worse.

**A small block that opens to a large one.** A block opens to at most 1 MiB, which is checked before memory is taken. A
reader who holds a compressed block of a hundred bytes may have to hold 1 MiB for it, and a share link's owner can
make the server do that: it holds one piece of a file at a time, and the bytes sent count against the same limits as before.

## Where a large file is cut

Large files are cut into pieces where their content says ([protocol.md](protocol.md#cutting)). Done plainly, the sizes
of the pieces would name the file: anybody with the same file would get the same sizes. Here the places depend on a
key of the file's own, so two pins, two paths and two epochs cut the same file differently. What remains:

- The number of pieces and the sum of their sizes say about how large the file is (for one that does not compress, exactly), as before.
- From one version to the next, the pieces that changed show about where a file was edited, within 1 MiB or two. Fixed pieces
  showed that too for a change in place. After an insertion they changed to the end of the file; now it shows where it was.
- Content that repeats exactly over more than a few MiB gives pieces that are equal, and so are seen to be. That was
  so before when the repetition fitted 1 MiB; it is so for more periods now.

## Small blocks in one object

In an object store kunai keeps small blocks together in packs ([architecture.md](architecture.md#packs)). Hashes, records and answers are the same as without.

- **Whoever can read the bucket or list it** (the store's operator, somebody with its keys) sees which small blocks arrived together, so which of them
  belong to one publish. Before, the store saw the same from the times at which objects were written, and still does for large blocks. Packs have random names and
  hold blocks of one request, so blocks of two pins are together only after somebody uploaded them in one request; the server takes a request for one pin.
- **A stranger** who is given a hash gets that block. No address serves a pack: `packs/` is not under the block address, and the CDN rule passes on `/ipfs/` and `/ipns/` alone.
  Where a bucket is itself public, a pack could be read by whoever knows its random name; packs are off by default there.
- **A removed block** is gone from the address when the removal is answered. Its sealed bytes stay in the pack, which nothing serves, until that is written again: after a
  minute, and within an hour as long as the store answers. A takedown writes the packs again before the command ends. Somebody with the bucket's keys can read the bytes until then; so could they before the removal.

## Known limitations

What is missing or untested today, beside what is said above. Fixes are welcome.

**Keys**

- The instance serves the code that handles the seed in a browser. See [above](#the-browser-the-server-serves-the-code-that-handles-the-seed).
- A seed cannot be changed, and an agent's seed cannot be taken back. The pin's ID is a key derived from the seed.
- A seed that is lost, with no recovery phrase and no passkey, is lost with all its pins.
- A link given as an argument shows in the machine's list of programs while the command runs. `-` and `KUNAI_LINK` avoid it.

**Content**

- What is removed from an instance stays in its backups until they expire, and on any IPFS node that fetched it.
- The secret scanner reads files. Commit messages and file names are not scanned, and it knows patterns, not every secret.
- Nothing finds a fork made by a tool that leaves its origin out.
- An operator cannot look into pins. Abuse is found by reports, which hand over a link.
- Nothing keeps a model from following an instruction in a text it reads. The tools only mark such text.

**Operation**

- One server, one database file with one writer. Two servers cannot share the work.
- A migration has no way back but the backup.
- How IPNS behaves on the public DHT with many pins has not been measured, nor have Kubo's announcements of very large sets.
- Kubo falls behind in long bursts of publishes. The instance goes on serving.
- The cache rules for a CDN in front of a bucket were tested against a stand-in, and only in part with Cloudflare itself.
- Power was never cut in a test: [durability.md](durability.md) is checked from the order of system calls.
- No independent test of load from many addresses was made.

**The web app**

- It is tested in Chromium. Firefox and Safari were not tested automatically, nor was a screen reader.
- An upload of a folder that is cancelled in the browser starts over. The command line goes on where it was.

**Dependencies**

- `chrono` has the advisory RUSTSEC-2026-0543, which `deny.toml` explains and allows.

## Open questions about the cryptography

Nobody outside the project has reviewed the cryptography. The constructions are in [protocol.md](protocol.md), a second
implementation in Python is in `crates/kunai-core/vectors`, and `cargo test -p kunai-core` runs the vectors and hostile input. These are the
questions that we would ask a reviewer first. `K` is a node key.

1. Is there a reduction, or an attack, for `K` as the key of both XChaCha20-Poly1305 and HMAC-SHA256?
2. Is checking the nonce on opening enough for key commitment at a level worth claiming, and does the order (open, then check) matter? Text is
   not released before the check, but a file of many pieces is written piece by piece.
3. Does an 8-byte public tag, `HKDF` of a node key, help an attacker who can guess names but has no key?
4. Is a chain of up to 512 HKDFs without salt sound as a tree of pseudorandom functions, when names are chosen by an attacker who may hold sibling keys?
5. One Ed25519 key signs for two protocols, ours and IPNS. Is separation by prefix enough, when IPNS's prefix is not ours to change?
6. Random nonces are random in schema 4 too. Should they be synthetic (HMAC with extra randomness)? The commitment does not help against a repeated nonce.
7. What should a design with seed rotation look like, given that the pin's ID is a key derived from the seed?
8. Is a 16-byte `HKDF` output of the root key enough as a public handle for a branch name, given that names like `refs/heads/main` are
   guessed at once, and that the handle stays until the pin is re-keyed?
9. Is `HKDF(K, label ‖ n ‖ associated data)` a sound use of `info` for a value that has to bind?
10. Should a name be reserved now for a quantum-safe signature beside the Ed25519 one?
