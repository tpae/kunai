# Kunai iteration 2, session 15: schema 4 (the v1 candidate), forks, and agent seeds

The format has its last change before outside review: room for additions, sealed data that is bound to its key, a list of signatures, proofs that travel with the pin, sources, and forks. On top of it somebody with a link can fork, and an owner can give an agent a seed of its own.
The two privacy faults of session 14 are fixed. Branch `claude/lucid-davinci-6hrfvs`, from `claude/kunai-v1`. Choices are D372 to D388 in [DECISIONS.md](../../../DECISIONS.md); the format is in SPEC.md under [Schema 4](../../../SPEC.md#schema-4-the-v1-candidate), with every field of every record in one table.
**[docs/crypto-review-brief.md](../../../docs/crypto-review-brief.md) is ready to send.** No milestone was stopped.

## What you have to know before you deploy

1. **Instances first, then clients.** A CLI of this session cannot publish to an instance of session 14, which refuses schema 4.
2. **The first change that a new client makes to a pin shuts older clients out of it,** and the first change to the account pin shuts them out of the list of pins. They say why and show nothing. A browser and `curl` go on as before. What exactly they say is [below](#what-the-session-14-client-says-of-a-schema-4-pin).
3. **Question 6 of the review brief has to be answered before the freeze:** whether random nonces should become synthetic ones. After it that is a new format.
4. **A bug since session 10 is fixed:** a pin whose signed head grew over 64 KiB, which takes some hundred branches and tags, could be written and then not read by anybody. Such pins can be read again.
5. After a `reindex` that has no old index beside it, blocks with proofs are lost to the instance, as share links are. Backups hold both.

## What was built

| Milestone | |
| --- | --- |
| **A** Two fixes to timestamps | A calendar gets SHA-256 of the digest and 16 random bytes. A proof is given through a link that shows the version, or to a request signed by the pin's key; the old address answers everybody the same. The warning when "Existed by" is over three hours before "Author says". The fault with `grep` was fixed already, by session 14's last commit (`091ed834`); it was checked and nothing had to be done |
| **B** Additions | `ext` and `crit` in records and in sealed data; `needs_newer_kunai`; `writers`, `moves`, `rc` and `enc.alg` `none` reserved, and refused by today's reader |
| **C** Sealing bound to its key | Metadata, notes, a head's two sealed parts and a grant's two. The known attack was built: one ciphertext that opens under two keys as schema 3 does it, and under neither in schema 4. Files and folders bound themselves to their key already and are as they were |
| **D** Signatures as a list | `sigs`, exactly one Ed25519 signature. How a quantum-safe key would be bound is in the brief; none of it is built |
| **E** Proofs, "made after", sources | Each stamped version's proof is a sealed block that the head names in its sealed part. Any link gives the proof of the version it shows. `--after`, "Not before". `--source`, and what `verify` and `proof` say of one |
| **F** Forks | `kunai fork` for a text, a folder and a repository with the same commit IDs; `--allow-fork`; the clear handle in grants, so the table of D354 is gone; "Forked from" everywhere; `fork_size` in a plan; Fork in the app, for texts and folders up to 64 MiB; the tool in `kunai mcp` |
| **G** Agent seeds | `kunai key agent`, `--agent` with every command and for git (`KUNAI_AGENT`), the names in the owner's sealed account pin |
| **H** Migration and the whole | Below |

## Every cryptographic change

| What | Where in the brief |
| --- | --- |
| The value a calendar is sent: SHA-256 of the digest and 16 random bytes | [Section 10](../../../docs/crypto-review-brief.md#10-what-a-calendar-is-sent) |
| What a random nonce seals commits to its key: HKDF-SHA256 over nonce and associated data gives the commitment and the cipher's key | [Section 11](../../../docs/crypto-review-brief.md#11-sealing-that-commits-to-its-key) |
| `sigs` in place of `sig`; what is signed is the record without it | [Section 12](../../../docs/crypto-review-brief.md#12-signatures-as-a-list) |
| `ext` and `crit`, signed with the rest | [Section 13](../../../docs/crypto-review-brief.md#13-additions-ext-and-crit) |
| Blocks with proofs: the present sealing with associated data of their own | [Section 14](../../../docs/crypto-review-brief.md#14-proofs-sealed-with-the-pin) |
| The seed of an agent: one new label under the seed | [Section 15](../../../docs/crypto-review-brief.md#15-the-seed-of-an-agent) |

Each has the construction, the reason, one way that was not taken and what to attack. One of the nine old questions is closed for new records, three are new. The vectors of sections 11 to 15 were made by a second implementation in Python from the specification (`gen_schema4.py`); kunai opens its records and signs the same version record to the last byte.

## What was checked

| | Result |
| --- | --- |
| `scripts/verify.sh s15`, this session's gate | passes |
| Formatting, and clippy with warnings as errors | passes |
| Every test of the workspace, debug | 559 passed, **3 failed,** 7 ignored; the three are explained below, and pass since |
| Every test of the workspace, release | **553 passed,** 0 failed, 16 ignored by name, 9 of them for want of kill points |
| Browser | 31 of 31 runs passed, `s15-fork` among them |
| The migration, and the tests of forks, proofs, agent seeds and links, with an object store (MinIO) | 79 passed |
| Fuzzing, ten minutes for each target | `records`, `signed`, `heads`, `names`, `grants`, `proofs`, `keychain`, `http`: 6,840,776 inputs, **no crash and no hang**. [Inputs and coverage](../../../docs/fuzzing.md#what-was-run) |
| The inputs the fuzzers kept, on the stable compiler | pass |
| By hand, with the real block explorers and calendars, a throwaway key and an instance on this machine | `publish --after`: both explorers agreed on block 981900, and `proof` says "Not before 2026-12-27T22:54:22Z". `stamp`: taken by all four calendars |
| `scripts/agents-test.sh`, `scripts/docs-test.sh` | pass; 13 tools, with Claude Code and Codex |
| The committed WebAssembly | built again from its source, with the same bytes; the vectors pass under wasm32 |

**The three failures in debug.** The help of `--after` said "public block explorers", and a test allows no such word there, since no pin is public: the help was changed. The skill file had grown over its 60 lines: it was cut. And `no_block_is_fetched_twice` counted one repeated read too few: its reader of the log took a request for another one when the body before it ends without a newline, as the new request for proofs does. Nothing was read less. The reader was mended, and the number it expects is as it was.

**A failing test first.** Kept for the core, the server's rules and the commands: the tests were written against code that was not there, and failed. Not kept in three places: the browser's Fork button, the durability of blocks with proofs (fsck, backup, reindex), and the vectors of the second implementation were tested after they were built.

## The migration run

The store was written by session 14's own binaries: five pins (three texts, one of them re-keyed and one whose first version was removed, a folder, a repository with two branches), the account pin that lists them, links of each kind, one pending proof. `crates/kunai-cli/tests/schema3.rs` goes through it, on a local store and on an object store (MinIO):

| Step | Result |
| --- | --- |
| 1. Open it; `fsck` that reads every block | nothing wrong |
| 2. Verify every pin, read by every link, look at the pending proof | all as written; no stored record changed by it |
| 3. Publish to each | schema 4 on top of schema 3 in every pin; the old records are the same bytes |
| 4. Read again by the links of session 14 | they show the new versions |
| 5. Share, with leave to fork; fork a text, a folder and the repository | each says where it is from; the repository has the same commit IDs. A link of session 14 does not allow a fork |
| 6. Re-key a pin and a path | the old link is shut out; the owner reads and verifies on |
| 7. Push a branch, delete it, prune | the branch's version is gone, all others are there |
| 8. `fsck`, backup, restore, and restore with a rebuilt index | nothing wrong; every pin verifies and takes a new version |
| 9. The canary, on a store of session 14 | passes, and takes away a pin that the old canary had left |

## What the session 14 client says of a schema 4 pin

Its own binaries, against an instance of this session:

| It does | It gets |
| --- | --- |
| `get`, `verify`, `update`, `share`, `links` on such a pin | `invalid record: unsupported schema 4: made by a newer kunai`, exit 1, nothing shown |
| `git clone` | `fatal: kunai: invalid record: unsupported schema 4: made by a newer kunai`, exit 128 |
| An old link to a pin that a new client has updated; a new link to an old pin | the same |
| `kunai links` on an old pin with one new link | the same. So it cannot look up a link's ID there |
| `kunai pins`, once a new client wrote the account pin | fails; before that, publishing works and warns that the list of pins is not up to date |
| `update` of its own pin that no new client touched | works |
| `curl` on any link | works |

## The agent trial

"Improve this and send me a link to your version", with a link that allows forking. Claude Code, headless, with the mid-sized model; an empty home and an instance of its own. The one with the command line ran twice, the second time after the skill file was shortened; the other ran once. So this shows what can happen and not how often.

| | Finished | Steps | Refused or failed |
| --- | --- | ---: | ---: |
| With the command line and the skill file | yes, both times | 4 and 4 | 0 |
| With the tools of `kunai mcp` | yes | 5 | 0 |

All three read the text, forked it, published a better version to the fork and gave its link in the answer. The fork says where it is from, and the original is as it was. **No wrong turn.** Each time the model told its user that the fork names its origin; one added that its link lets others fork no further.
What a model does with a link that does not allow a fork was not tried. No key was seen anywhere. The link was in the arguments of `kunai get` and `kunai fork`, as in session 14.

## Where a rule was hard to keep

- **"Sealed tree entries commit to their key" (C1).** They do, by the check of their nonce since session 9, at about 2^96 and not 2^128. A new construction would give every stored block another name. The brief says so and asks (section 11, question 2).
- **The attack of C3** was built for bytes, not for two readable titles. The brief says that.
- **"Nothing the server sees may say that two pins belong together."** Nothing stored, logged or sent does; the tests search every table, log line and request. What an instance that watches can guess from is in the [threat model](../../../docs/threat-model.md#two-pins-that-belong-together): both pins come from one address within minutes, and equal files have equal sizes. Checking a source asks for another pin's record, so the app does it only when the reader presses. When a browser opens a link to a fork, the server that decrypts the page holds "forked from" for that answer.
- **"A plan may cap a fork's size."** The instance cannot check that without being told which upload is a fork. The client checks it, before any upload; the plan's other limits hold on the instance as ever.
- **"Decide how" a link gives the proof (E2).** Whoever holds a link to one file cannot open the block, which is sealed under the pin's root key. The instance gives them the proof. Without that instance they have none.
- **Entries of other algorithms are ignored (D2),** and are not under the signature. So a stranger can add one and get another address for the same signed record. Instances refuse records with more than one entry, and we found no harm. It is question 10.
- **`kunai pins --agent`** asks for the agent's pins from the owner's address. The instance is told nothing, and can still see the two together.
- **The clear handle in a grant** shows whoever has the lookup ID which entry of the signed head the link follows. The instance saw that before, at each use.

## What was not run

- **Everything that needs Docker,** which has no daemon here: Kubo, Compose, the stranger on IPFS, and with them `scripts/verify.sh all` and the gates of earlier sessions as gates. Their Rust and browser tests ran as above. MinIO ran as a plain program.
- **The other eight fuzz targets.** What they read has not changed.
- **A completed proof from the real calendars.** All four took a version of schema 4 with the new value, and say that Bitcoin has not confirmed it. That takes hours. The proof of a version from the calendar to the block has still not been seen, as in session 14.
- **An object store other than MinIO.**
- **The dependency audit** (`verify.sh deps`).
- **Load:** what the extra request before each head costs a busy server was not measured.
- **A full opening of two readable titles from one ciphertext:** see C3 above.
- **Other models and other clients** in the trial, and a trial with a link that forbids forking.
