# Kunai iteration 2, session 15: schema 4 (the v1 candidate), forks, and agent seeds

The format has its last change before outside review: room for additions, sealed data that is bound to its key, a list of signatures, proofs that travel with the pin, sources, and forks. On top of it somebody with a link can fork, and an owner can give an agent a seed of its own.
The two privacy faults of session 14 are fixed. Branch `claude/lucid-davinci-6hrfvs`, from `claude/kunai-v1`. Choices are D372 to D388 in [DECISIONS.md](DECISIONS.md); the format is in SPEC.md under [Schema 4](SPEC.md#schema-4-the-v1-candidate), with every field of every record in one table.
**[docs/crypto-review-brief.md](docs/crypto-review-brief.md) is ready to send.** No milestone was stopped.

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
| The value a calendar is sent: SHA-256 of the digest and 16 random bytes | [Section 10](docs/crypto-review-brief.md#10-what-a-calendar-is-sent) |
| What a random nonce seals commits to its key: HKDF-SHA256 over nonce and associated data gives the commitment and the cipher's key | [Section 11](docs/crypto-review-brief.md#11-sealing-that-commits-to-its-key) |
| `sigs` in place of `sig`; what is signed is the record without it | [Section 12](docs/crypto-review-brief.md#12-signatures-as-a-list) |
| `ext` and `crit`, signed with the rest | [Section 13](docs/crypto-review-brief.md#13-additions-ext-and-crit) |
| Blocks with proofs: the present sealing with associated data of their own | [Section 14](docs/crypto-review-brief.md#14-proofs-sealed-with-the-pin) |
| The seed of an agent: one new label under the seed | [Section 15](docs/crypto-review-brief.md#15-the-seed-of-an-agent) |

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
| Fuzzing, ten minutes for each target | `records`, `signed`, `heads`, `names`, `grants`, `proofs`, `keychain`, `http`: 6,840,776 inputs, **no crash and no hang**. [Inputs and coverage](docs/fuzzing.md#what-was-run) |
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
- **"Nothing the server sees may say that two pins belong together."** Nothing stored, logged or sent does; the tests search every table, log line and request. What an instance that watches can guess from is in the [threat model](docs/threat-model.md#two-pins-that-belong-together): both pins come from one address within minutes, and equal files have equal sizes. Checking a source asks for another pin's record, so the app does it only when the reader presses. When a browser opens a link to a fork, the server that decrypts the page holds "forked from" for that answer.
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

# Kunai iteration 2, session 14: timestamps, three fixes, and an agent trial

An owner can have a version stamped into the Bitcoin chain, and anybody with a link can check by when it existed without trusting the instance. Three faults of session 13 are fixed, and a model has used kunai with no help.
Branch `claude/vibrant-hopper-l2b262`, from `claude/kunai-v1`. Choices are D362 to D371 in [DECISIONS.md](DECISIONS.md); what it does is in SPEC.md under [Timestamps](SPEC.md#timestamps).
**No record, schema or cryptographic construction changed.** The index has one new table (migration 14).

## What you have to know before you deploy

1. **The server speaks to other hosts now:** four public OpenTimestamps calendars, and two block explorers. It does so when an owner presses "Stamp this version" or has uploaded a proof. `KUNAI_CALENDARS=off` stops the sending. A host with a closed firewall needs the six names in [docs/self-hosting.md](docs/self-hosting.md).
2. **`kunai share` sends one hash to the calendars by itself,** as you asked, if the version has no proof. `KUNAI_CALENDARS=off` stops that too.
3. **No completed proof of a kunai version was seen from the real calendars yet.** Bitcoin takes hours. What was seen is under [The real ones](#the-real-calendars-and-sources).

## What was built

| Milestone | |
| --- | --- |
| **A** Stamping | `kunai stamp`, `--version`, `--upgrade` (one pin, or all on the machine); upload by a signed request; the instance stamps for the app and completes what it holds, after 30 minutes and then ever longer, 60 times; `share` stamps after it has printed the link, within 5 seconds. Limits: 12 an hour for a pin, 60 for an address |
| **B** Checking | `kunai proof`, `kunai compare`, and `verify` with the proof and the content ID. The parser is our own and takes SHA-256, append and prepend. Two sources have to agree; a node of one's own can be one |
| **C** Links and agents | `/s/<token>/proof`, the header `Kunai-Timestamp`, `timestamp` in `/about`, lines in `agents.txt` and the skill file, three tools in `kunai mcp` (12 now) |
| **D** The app | "Existed by", the block, "Author says", what it is worth and the command that checks it, in Details; "Stamp this version" for the owner |
| **E** Fixes | `kunai unshare <link>` works alone. Every command that takes a link takes `-` and `KUNAI_LINK`, and `kunai mcp` uses that; git takes `kunai::link`. A call whose client goes away is dropped, which docs/agents.md says |
| **F** The trial | `scripts/agent-trials.mjs`; two runs, below |

The planned parts of schema 4 are in SPEC.md, and none of them is built.

## What was checked

| | Result |
| --- | --- |
| `scripts/verify.sh s14`, this session's gate | passes |
| `scripts/verify.sh lint` | passes |
| Every test of the workspace, debug | 518 passed, **1 failed,** 6 ignored; the failure is explained below, and passes since |
| Every test of the workspace, release | **511 passed,** 0 failed, 16 ignored by name, 9 of them for want of kill points |
| Browser | 28 of 29 runs passed. `s5-shell` failed on a fault of this session: the new row had taken the name by which that test finds another line. Fixed; it and `s14-stamp` pass since, the others were not repeated |
| `scripts/agents-test.sh`, `scripts/docs-test.sh` | pass; 12 tools, with Claude Code and Codex |
| Fuzzing `proofs` | one minute, 879,961 inputs, no crash and no hang. Short: the other targets were not run |
| The committed WebAssembly | built again after the last change to its source, with the same bytes |

**A failing test first.** `a_link_is_revoked_with_the_link_alone` and `a_link_need_not_be_an_argument` failed before their fixes. The tests of timestamps were written after most of the code, not before; that rule was not kept there.

**The failure in debug** is an old fault in a test: `a_command_runs_for_each_version` gives a link's random token to `grep`, which takes one that begins with `-` for an option. That happens in one of 64 runs.

**What each refusal says:** a proof for another version, one cut short, one with a calendar that is not listed, one that leads elsewhere, two sources that disagree, and only one that answers have a code each. The tests check the codes from the command line, and the first four from the instance too.
The fake calendars were asked what they had heard: 32 bytes for each version, and no name, pin, link or token.

## The real calendars and sources

They were out of reach at first; you allowed them near the end. By hand, on 27 December 2026, with a throwaway key and an instance on this machine:

- **Stamping:** all four calendars took a version from `kunai stamp`, and a second one from `kunai share`, which needed 1.7 seconds with them.
- **Completing:** `--upgrade` asked all four, and each said that Bitcoin had not confirmed it. Asked for the last time 49 minutes after the stamping: the same.
- **Checking:** both explorers give the three block headers that are recorded in the fixtures, byte for byte. kunai's own code then checked a recorded real proof (block 523364, "Existed by 2018-05-19T08:50:49Z") against both.
- **The recorded proofs are of files, not of versions of a pin.** They come from the OpenTimestamps project's examples.

## The agent trial

Claude Code, headless, with a mid-sized model; an empty home and an instance of its own for each trial. All ran once in each run, so this shows what can happen and not how often.

| Trial | Run 1: finished, steps | Run 2: finished, steps |
| --- | --- | --- |
| 1 Read only, nothing installed | yes, 5 | yes, 7 |
| 2 Write, with the skill file | yes, 4 | yes, 4 |
| 3 The loop, writer | **no,** 10 | yes, 13 |
| 3 The loop, reader | yes, 5 | yes, 7 |
| 4 Write, with tools | yes, 3 | yes, 3 |
| 4 The loop with tools, writer | **no,** 11 | yes, 12 |
| 4 The loop with tools, reader | yes, 7 | yes, 8 |

No command was refused and none failed, in either run. In trial 1 the model found `/agents.txt` by the header that points there, and waited with `/after/<n>`.

**Every wrong turn, and what was changed:**

1. **It took `Kunai-Proof: none` for a missing signature** and told its user that it could not say who published the text. The header is called `Kunai-Timestamp` now, and `agents.txt` says that every version is signed. Not seen again.
2. **Both writers of the loop were asked for the link and never said it:** it stood in the output of a command, which the user does not see. The skill file and the tools say so now. In run 2 the writer with tools gave it at once. **The one with the command line still gave it only at the end,** and spoke of "the link above" before.
3. **Both writers went on waiting after the last step.** That was the trial's fault: its last text did not say that the plan was finished, only that it would be. The trial has a last revision now.

**Where a link or a key was seen.** No key anywhere, and no command that would print one. Links were in the answers where one was asked for, in no file, and in arguments of commands: `kunai get <link>` and `curl <link>`, in both runs. The skill file now says how to avoid that where others use the machine. No model did it, and none had been told that there were others.

## Where a rule was hard to keep

- **"The version record's CID and nothing else", and "a calendar learns one hash".** OpenTimestamps clients put a random nonce before the hash, so that the calendar cannot recognise it. Here the hash is the one in the CID, so a calendar that also meets the CID can tell that this version was stamped, and from which address (D365). It can open nothing.
- **"No argument of a running kunai holds a token": git does.** `git clone kunai::<link>` has the link in git's arguments and in `.git/config`. `kunai::link` with `KUNAI_LINK` is the way without; it cannot be forced. The same goes for whatever a person or a model types.
- **"Never owner, author".** The messages speak of a pin's owner and of "its signer", as they did, where they say who may stamp. No sentence says it of what a proof shows, and a test looks for the words in what `compare` and the app print.
- **"The instance completes", and "without trusting it".** It checks a completed proof with two sources of its own before it says so in a header. That is still its word, and every place that shows it says so.
- **"`share` never delays".** The link is printed first. The command itself ends up to 5 seconds later if a calendar hangs.
- **Two explorers that lie together** can make up a header: its proof of work is not checked. Whoever needs more sets `KUNAI_BITCOIN_NODE`.
- **"Never give a trial a real key."** The trials ran as this machine's user, so a model could have looked beyond its home. The record shows that none did.

## What was not run

- **A real proof of a pin's version from the calendar to the block:** see above.
- **A real Bitcoin node.** The node's interface was tested against a fake one.
- **Everything that needs Docker,** which has no daemon here: Kubo, MinIO, Compose, the stranger on IPFS, and with them `scripts/verify.sh all` and the gates of earlier sessions as gates. Their Rust and browser tests ran as above.
- **The dependency audit** (`verify.sh deps`). No new crate came in; the CLI now uses two that the workspace had.
- **Load:** what many stamps cost a server was not measured.
- **Other models and other clients** in the trials, and more than one run of each.

# Kunai iteration 2, session 13: following a link, and tools for agents

An agent that is handed a share link can now read it, ask cheaply whether it changed, wait for the next version, and learn all of that from the instance.
An agent that writes has `kunai wait` and `kunai mcp` in the one binary. Branch `claude/vibrant-hopper-44smdd`, from `claude/kunai-v1`.
Choices are D354 to D361 in [DECISIONS.md](DECISIONS.md); what it does is in SPEC.md under [Following a link](SPEC.md#following-a-link).
**No record, schema or cryptographic construction changed.**

## What you have to know before you deploy

1. **Errors under `/s/` and `/api/` are text now,** `code: sentence`, as you asked. They were JSON under `/api/`. Installed CLIs and git helpers still get JSON (their `User-Agent` counts as asking). A script of somebody's own has to send `Accept: application/json`, and a page of the app that was open during the upgrade shows worse messages until it is loaded again.
2. **A proxy in front must allow a request to take a little over 50 seconds,** or set `KUNAI_WAIT_MAX` lower.

## What was built

| Milestone | |
| --- | --- |
| **A** Change checks | `ETag` from the version and the form on every answer; 304 without a key or a block, which a test counts; `HEAD` everywhere under `/s/` |
| **B** Waiting | `Prefer: wait=<s>` with `If-None-Match`, and `/after/<n>` by address alone; caps by link, address and in all; `kunai_waits` and `kunai_waits_total`. A revoke, an end, a removal and a shutdown end the wait. A link to one version says at once that it never changes |
| **C** It explains itself | `/about`, `/agents.txt` (63 lines), `Link: rel="help"` on every answer, 37 error codes, each in SPEC.md, which a test compares |
| **D** The CLI | `kunai wait` with `--after`, `--timeout` (exit code 3) and `--exec`. The first run already worked and never printed the seed; it now names the file and how to back it up. **A fault found there:** several first runs at once failed, or could read half a key file. `kunai update <pin> -` worked already |
| **E** Tools | `kunai mcp` with nine tools; [docs/agents.md](docs/agents.md) for Claude Code and Codex; a skill file (55 lines), also at `/agents/skill.md`; an `AGENTS.md` |
| **F** The whole loop | `crates/kunai-cli/tests/loop.rs`: writer and reader are processes, the server a third party to both |

## What was checked

| | Result |
| --- | --- |
| `scripts/verify.sh s13`, this session's gate | passes, 3.5 minutes |
| `scripts/verify.sh lint` | passes |
| Every test of the workspace, debug | **498 passed,** 0 failed, 6 ignored by name |
| Every test of the workspace, release | **486 passed, 2 failed,** 15 ignored by name, 9 of them for want of kill points. Both failures are explained below; their two files pass in release since (22 tests), and the others were not repeated after that fix |
| Browser | all 29 runs, 203 checks |
| The whole loop | passes on local disk and in MinIO. The reader had each revision before the `kunai update` that made it had ended, and the end of the link 5 ms before `kunai unshare` had |
| The new tests with blocks in MinIO | pass; `e2e` and `links` too |
| `kunai mcp` with the client library of the protocol's authors | nine tools listed; publish, share, read by a second party, update, and the wait saw it |
| `docs/agents.md` | every command ran, with Claude Code 2.1.358 and Codex 0.180.0. Claude Code connected to `kunai mcp`; Codex lists it, which does not start it |
| `scripts/m3-e2e.sh`, `scripts/m6-e2e.sh`, the `kubo_queue` tests, `scripts/docs-test.sh` | pass, all but the last with Kubo |

**The two failures in release:**

- `it_stops_what_nobody_waits_for_and_opens_no_port` found **a real fault:** when a client went away in the moment that a tool started, the program was left running. It is fixed (D360), with a test that left up to 64 programs behind before.
- `get_is_the_same_by_stream_and_by_block` builds the CLI itself, and did so in the second in which this machine's Rust was replaced by 1.101. It passes when repeated. What replaced it is not known; nothing in this repository does.

**A failing test first:** the 21 new server tests were run against the code from before, where all 21 fail. They were written before the code was tried, but not all before it was written. For the CLI's tests this check was not made.

## The load test

10,000 requests held by one server, release build, 4 cores and 16 GB, client and server on the same machine, blocks on the local disk (`scripts/waits-load.sh`, about 30 seconds). Two runs; where they differ, both.

| How they wait | Memory for each, with its connection | From the publish's answer to the last waiter's first byte |
| --- | ---: | ---: |
| `/after/<n>`, all on one link | 28 KiB | 2.1 s |
| `If-None-Match` and `Prefer`, all on one link | 28 KiB | 1.8 s |
| By lookup ID, as `kunai wait` does | 26 KiB | 0.35 s |
| `/after/<n>`, over 100 links, one of them published to | 32 and 28 KiB | 0.03 and 0.04 s (100 waiters) |

An open connection that asks for nothing takes 10 KiB of that. All 10,000 were held within 0.6 s, and the server took 294 MiB with them at most in the first row. The two seconds are 10,000 answers that are each opened with the token of their own request, 16 at a time. The caps were raised for this; by default a link has 64 waiters.

## Where a rule was hard to keep

- **"A 304 unwraps no key", but which branch a link follows is sealed with the key.** The tag therefore carries the hash of the branch's name that the signed head already shows to anyone, and the server remembers that hash for each lookup ID, in memory. A request that has neither is answered in full, not with a guess.
- **"A held request unwraps no key."** `/after/<n>` on a link that nobody opened since the server started has to open it once. That request is answered at once, with 204 if there is nothing, and is not held.
- **"`HEAD` without decryption": one exception.** In that same case `HEAD` unwraps the grant, though it reads no content. It also leaves out what only content tells: length, type, and whether a path exists.
- **"It holds only what it needs."** That includes the request, and the request has the token, now for up to 50 seconds and not some milliseconds. Without it the next version could not be opened. `kunai wait` never sends a token.
- **"`/about` contains no more than the headers", and it should say what the link follows and when it ends.** Both are asked for and are not in the headers. It says "branch" or "tag", never the name.
- **A dead link is the same as one that never was,** at every address, as before. New is that a *working* link asked for a version it does not have says `version_not_found`, where it answered like a dead one.
- **Access logs:** they hold the route's pattern, also for the new paths, as before.

## What an agent still cannot do without help

- **Publish without the binary.** Plain HTTP reads and waits; writing needs `kunai`, and installing it needs a shell.
- **Wait for its own pin without a link.** `kunai wait` takes share links.
- **Be woken.** It has to hold a request or a process. Nothing calls it.
- **See more than 80,000 bytes of a file through a tool,** or allow a link that shows a possible secret: that is for a person, on the command line.
- **Trust what it reads.** The text is marked as somebody else's; whether a model holds to that is up to the model.
- **Pass on a link unseen on a shared machine:** the command line of a running `kunai` shows it to other users there.
- Fork and stamp do not exist yet.

## What was not run

- **`scripts/verify.sh all`.** The gates of earlier sessions did not run as gates (it takes about two hours). All their Rust and browser tests ran as above; not their other scripts: Compose, the stranger on IPFS, gateway conformance, crash and backup scripts, dependency audit, fuzzing, and the check that the WebAssembly is the committed bytes.
- **The replica tests** with Litestream, which pass without doing anything where it is missing.
- **The scale and speed scripts** of session 12. Whether reads and publishes are as fast as before was not measured.
- **A model using the tools.** The two clients were set up and connected; no agent was given a task.
- **A real proxy or CDN in front of a held request,** a network that loses packets, and more than one machine: the load test's client shared the server's four cores.
- **MinIO's image** could not be fetched here, so the pinned source was built (`KUNAI_MINIO_BIN`). Chromium was the only browser, Linux the only system.
- **CI:** nothing here depends on it, and it was not looked at.

# Kunai iteration 2, session 12: smaller on disk, faster over a network

Content is compressed before it is sealed, large files are cut where their content says, small blocks share an object in an object store, writes that
arrive together share a transaction, and many blocks come in one request. Branch `claude/ecstatic-cori-4ahgda`, from the default branch, which holds session 11.
Choices are D309 to D340 in [DECISIONS.md](DECISIONS.md); the designs are in SPEC.md under [Compression](SPEC.md#compression), [Cutting](SPEC.md#cutting) and [Packs](SPEC.md#packs).
**Nothing that existed is sealed, signed or derived differently.** What is stored today stays as it is and readable.

flask's whole history now takes 5.98 times git's size, where it was 16.4. Into and out of an object store 80 ms away, a repository goes up to 30 times faster. **Three targets are missed:**

- **64 clients publish 1.8 times as fast as before, not 3 times.** A publish waits for four flushes of the disk, one after the other, and no order that keeps every promise needs fewer (D329).
- **A clone of flask at 20 ms takes 5.7 times git's time, not 5.** It was 13.8. What is left is processor time on the four cores that client, server and git share.
- **Publishing 1 GiB of random bytes is 8 to 17% slower than before.** That is the price of finding out where to cut, about 1.25 seconds of processor time for each GiB, on data that gains nothing from compression.

## How to check it

```bash
scripts/setup.sh           # new: a C compiler for zstd; clang 18 to rebuild the browser's module
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all      # or s12, this session's gate alone
scripts/net-bench.sh mine  # the measurements below, about 40 minutes
```

**Result:** `scripts/verify.sh all` passed as one run on Linux, at commit `bbc223fb`: exit 0, all 28 gates, 121 minutes, 18 GB of disk at the most. 449 tests ran in debug and 440 in release, where 14 are ignored by name: 9 need kill points, which a release build has not, 2 are tools, and 3 belong to the scale scripts, which `verify.sh` does not run.
After it only documents changed, and one test of those scripts.

**The scale scripts** ran on their own afterwards. `scripts/git-scale-test.sh` passes (10,000 files: clone 4.7 s, push of one commit 0.20 s). `scripts/scale-test.sh` failed at first, and does so on the default branch too: `free_plan_refuses_the_scale_repository` uploaded the small files alone, which fit the free plan, since large ones are made as they are sent. It now uploads both, and the script passes.

It was not the first try. What stopped the earlier ones:

- `big.localhost` did not resolve on this machine. The gate stopped and named the line for `/etc/hosts` that helps.
- Two new tests of packs need kill points and were not ignored in release builds.
- A new test of the git helper started two servers at once, which wait for each other when Kubo is there. It hung for half an hour.
- `big-load.sh` found the server's disk growing too much: a real fault (D340, below).
- `m6-e2e.sh` stumbled over a link ID with a "-" in front.
- `a_pack_that_was_never_finished_goes` looked for a row an instant before it was deleted. It now waits for both; 18 runs on a busy machine passed after that.

**CI does not run.** GitHub starts no job, as since session 9 (billing). Everything here was checked by `scripts/verify.sh` on Linux and by nothing else.

## What you have to do

1. **Before an upgrade, read [docs/self-hosting.md](docs/self-hosting.md#the-cdn-rule).** Beside a CDN that reads the bucket itself, small blocks need rule 5, and packs stay off there until you turn them on (`KUNAI_PACKS=on`). With a bucket behind the server they turn on by themselves.
2. **There is no way back for what is written from now on.** An older `kunai` cannot read a pin with compressed blocks ("decryption failed: tree block"), and an older server cannot read packs. Upgrade clients first, back up, then the server.
3. **Send the review brief out with its two new sections,** [8](docs/crypto-review-brief.md#8-compression-inside-the-seal) and [9](docs/crypto-review-brief.md#9-where-a-large-file-is-cut).
4. Decide about compression by default. It leaks through size where somebody else's text lies beside a secret in one file; [the threat model](docs/threat-model.md#compression) says what an attacker needs. `kunai compression <pin> off` turns it off.

## The targets

Medians, blocks on the local disk unless it says MinIO. 0, 20 and 80 ms are round trips.

| Target | Baseline | Now | |
| --- | ---: | ---: | --- |
| flask's history at no more than 6 times git's size | 16.43 | **5.98** | met, by 0.3% |
| Publish and clone no slower in any profile: small pins, Go, flask | | up to 97% faster; the largest loss is 4% (0.02 s) in an update of ten files, within noise | met |
| ...and a 1 GiB file of random bytes | 4.86 s, 5.94 s, 8.12 s at 0, 20, 80 ms | 5.70 s, 6.44 s, 8.99 s | **missed: 8 to 17% slower** (MinIO: 7 to 12%) |
| 1 KiB inserted near the start of 1 GiB uploads under 2% | 100% | 0.09% (1.0 MB) | met |
| First publish of Go into MinIO within 2 times the local store, loopback | 1.62 times | 3.78 s against 4.28 s: 0.88 times | met |
| ...and within 3 times at 20 ms | 2.7 times | 5.63 s against 4.68 s: 1.2 times | met |
| 64 clients: 3 times the publishes a second | 1,037 | 1,886: 1.8 times (2.2 at 20 ms) | **missed: 60% of the target** |
| ...with link reads no slower | 6,384 | 6,544 | met |
| The panel usable in under 1 s at 20 ms with 10,000 pins | 455 ms | 440 ms | met, and was before |
| A clone of flask at 20 ms within 5 times git's from a local bare repository | 7.79 s: 13.8 times | 3.55 s against 0.62 s: 5.7 times | **missed by 14%** |
| `kunai get` of Go at 20 ms within 1.5 times its loopback time | 1.32 times | 1.28 s against 1.17 s: 1.09 times | met |

## Every measurement

Baseline is the default branch at `89a00a19`, "after" is `db1ef0b3`. The round trip lies between client and server, and in MinIO's case also between server and store. Medians: two rounds in which the two builds took turns, one to three runs in each, but for the baseline in MinIO,
which was measured in one round (its cell at 80 ms alone takes 50 minutes). Client, server and store shared 4 cores. Differences under about 10% are within what the same build does from one run to the next. Every sample is in [docs/bench/session-12](docs/bench/session-12).

Two changes came after the table. The index's log starts over earlier and whoever writes (D340): the load test, two runs of each build in turns, differs by less than 8% in every number, up and down. And the server gives freed memory back (D339). Measured at 0 ms, in turns with the build of the table, it was between 7% faster and 9% slower in the times of Go, flask and the large file, about as far apart as two runs of `git clone`, which it does not touch (`with-d339`, `without-d339`). With it the server takes
95 MiB at most while 1 GiB is published to the local disk, where the table's build took 327 and the baseline 103.

`x64` and `x256` are clients at once; "p99" is the time that 99 of 100 stay under. "Sent and received" is what passed between client and server. No request failed.

**What got worse beside the targets:** with everything at once into MinIO (`x256 mixed`), the slowest 1% of publishes take 45% longer at 20 ms and 114% longer at 80 ms (660 ms, now 1,412), and at 0 ms the slowest links 30% longer. The number of requests a second did not fall in these. The cause was not looked for.

### Blocks on the local disk

| | 0 ms: before | after |  | 20 ms: before | after |  | 80 ms: before | after |  |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| pins: get | 0.013 s | 0.011 s | -15% | 0.179 s | 0.177 s | -1% | 0.661 s | 0.660 s | -0% |
| pins: publish | 0.043 s | 0.040 s | -8% | 0.489 s | 0.478 s | -2% | 1.76 s | 1.74 s | -1% |
| go: clone | 3.85 s | 2.21 s | -43% | 4.17 s | 2.26 s | -46% | 6.05 s | 2.80 s | -54% |
| go: clone, sent and received | 165.7 MB | 41.56 MB | -75% | 165.7 MB | 41.56 MB | -75% | 165.7 MB | 41.56 MB | -75% |
| go: get | 1.30 s | 1.17 s | -10% | 1.72 s | 1.28 s | -26% | 4.34 s | 1.97 s | -55% |
| go: publish | 5.97 s | 4.28 s | -28% | 7.01 s | 4.68 s | -33% | 7.90 s | 6.49 s | -18% |
| go: stored | 165.0 MB | 40.85 MB | -75% | 165.0 MB | 40.84 MB | -75% | 165.0 MB | 40.85 MB | -75% |
| go: objects | 18,736 | 18,740 | +0% | 18,736 | 18,740 | +0% | 18,736 | 18,742 | +0% |
| go: update10 | 0.523 s | 0.544 s | +4% | 1.78 s | 1.81 s | +2% | 5.53 s | 5.46 s | -1% |
| go: update10, sent and received | 1.66 MB | 1.20 MB | -28% | 1.66 MB | 1.20 MB | -28% | 1.66 MB | 1.20 MB | -28% |
| flask: clone | 4.72 s | 3.13 s | -34% | 7.79 s | 3.55 s | -54% | 16.70 s | 5.66 s | -66% |
| flask: clone, sent and received | 232.9 MB | 108.2 MB | -54% | 232.9 MB | 108.2 MB | -54% | 232.9 MB | 108.2 MB | -54% |
| flask: git clone | 0.603 s | 0.623 s | +3% | 0.566 s | 0.621 s | +10% | 0.594 s | 0.573 s | -4% |
| flask: import | 18.81 s | 15.25 s | -19% | 22.37 s | 15.41 s | -31% | 23.99 s | 17.63 s | -27% |
| flask: import, sent and received | 210.4 MB | 78.26 MB | -63% | 210.4 MB | 78.26 MB | -63% | 210.4 MB | 78.26 MB | -63% |
| flask: shallow | 0.093 s | 0.083 s | -11% | 0.304 s | 0.294 s | -3% | 0.905 s | 0.891 s | -2% |
| flask: stored | 207.7 MB | 75.52 MB | -64% | 207.7 MB | 75.52 MB | -64% | 207.7 MB | 75.52 MB | -64% |
| flask: objects | 26,633 | 26,633 | +0% | 26,633 | 26,633 | +0% | 26,633 | 26,633 | +0% |
| flask: stored / git | 16.43 x | 5.98 x | -64% | 16.43 x | 5.98 x | -64% | 16.43 x | 5.98 x | -64% |
| big: get | 3.76 s | 3.76 s | +0% | 3.95 s | 4.22 s | +7% | 6.02 s | 5.82 s | -3% |
| big: get, sent and received | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% |
| big: insert 1 KiB | 5.57 s | 2.95 s | -47% | 6.81 s | 3.35 s | -51% | 9.70 s | 5.06 s | -48% |
| big: insert 1 KiB, sent and received | 1,074 MB | 1.02 MB | -100% | 1,074 MB | 1.05 MB | -100% | 1,074 MB | 0.951 MB | -100% |
| big: publish | 4.86 s | 5.70 s | +17% | 5.94 s | 6.44 s | +8% | 8.12 s | 8.99 s | +11% |
| big: publish, sent and received | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% |
| big: range 1 MiB | 0.020 s | 0.025 s | +23% | 0.187 s | 0.175 s | -6% | 0.666 s | 0.618 s | -7% |
| big: range 1 MiB, sent and received | 2.14 MB | 2.04 MB | -5% | 2.14 MB | 1.87 MB | -12% | 2.14 MB | 1.65 MB | -23% |
| load: all x256 mixed | 2,891 /s | 3,963 /s | +37% | 2,624 /s | 3,193 /s | +22% | 2,692 /s | 2,765 /s | +3% |
| load: all x256 mixed, p99 | 1,576 ms | 417.6 ms | -73% | 822.8 ms | 270.9 ms | -67% | 166.3 ms | 168.2 ms | +1% |
| load: link x256 mixed | 1,746 /s | 2,386 /s | +37% | 1,578 /s | 1,913 /s | +21% | 1,615 /s | 1,653 /s | +2% |
| load: link x256 mixed, p99 | 123.8 ms | 124.8 ms | +1% | 154.6 ms | 141.7 ms | -8% | 204.5 ms | 187.1 ms | -9% |
| load: link x64 | 6,384 /s | 6,544 /s | +3% | 2,962 /s | 2,927 /s | -1% | 774.1 /s | 767.8 /s | -1% |
| load: link x64, p99 | 18.30 ms | 18 ms | -2% | 23.50 ms | 25.70 ms | +9% | 164.2 ms | 166.1 ms | +1% |
| load: publish x1 | 245.8 /s | 383.6 /s | +56% | 35.70 /s | 40.75 /s | +14% | 11.50 /s | 11.70 /s | +2% |
| load: publish x1, p99 | 7.40 ms | 5.10 ms | -31% | 32.30 ms | 26.45 ms | -18% | 169 ms | 165.8 ms | -2% |
| load: publish x256 mixed | 233.9 /s | 316.5 /s | +35% | 210.5 /s | 256.8 /s | +22% | 218.1 /s | 218.4 /s | +0% |
| load: publish x256 mixed, p99 | 304.6 ms | 196.1 ms | -36% | 282.6 ms | 195.5 ms | -31% | 220.6 ms | 181.8 ms | -18% |
| load: publish x64 | 1,037 /s | 1,886 /s | +82% | 744 /s | 1,606 /s | +116% | 693.4 /s | 686.6 /s | -1% |
| load: publish x64, p99 | 112.1 ms | 55.50 ms | -50% | 172.1 ms | 62.70 ms | -64% | 173.1 ms | 174.4 ms | +1% |
| load: unpin x256 mixed | 58.10 /s | 79.85 /s | +37% | 51.60 /s | 66.05 /s | +28% | 49.80 /s | 55.05 /s | +11% |
| load: unpin x256 mixed, p99 | 2,519 ms | 889 ms | -65% | 1,118 ms | 577.1 ms | -48% | 148.3 ms | 141.3 ms | -5% |
| panel: panel again, 100 pins | 84 ms | 81 ms | -4% | 107 ms | 113.5 ms | +6% | 166 ms | 165 ms | -1% |
| panel: panel again, 10000 pins | 98 ms | 93.50 ms | -5% | 113 ms | 120 ms | +6% | 177 ms | 172.5 ms | -3% |
| panel: shared link | 79.50 ms | 80 ms | +1% | 144.5 ms | 142 ms | -2% | 383 ms | 382.5 ms | -0% |
| panel: shared link, requests | 12 | 15 | +25% | 9 | 14 | +56% | 9 | 14 | +56% |
| panel: shared link, bytes | 319.0 kB | 189.7 kB | -41% | 120.1 kB | 122.8 kB | +2% | 120.1 kB | 113.4 kB | -6% |
| panel: sign in to rows, 100 pins | 175 ms | 178.5 ms | +2% | 405 ms | 403.5 ms | -0% | 1,074 ms | 1,070 ms | -0% |
| panel: sign in to rows, 100 pins, requests | 34 | 31 | -9% | 35 | 32 | -9% | 35 | 32 | -9% |
| panel: sign in to rows, 100 pins, bytes | 58.96 kB | 57.22 kB | -3% | 58.96 kB | 57.22 kB | -3% | 58.96 kB | 57.22 kB | -3% |
| panel: sign in to rows, 10000 pins | 236 ms | 208.5 ms | -12% | 455 ms | 439.5 ms | -3% | 1,123 ms | 1,126 ms | +0% |
| panel: sign in to rows, 10000 pins, requests | 36 | 31 | -14% | 37 | 32 | -14% | 37 | 32 | -14% |
| panel: sign in to rows, 10000 pins, bytes | 86.40 kB | 83.15 kB | -4% | 86.40 kB | 83.15 kB | -4% | 86.40 kB | 83.15 kB | -4% |
| panel: start page ready | 151.5 ms | 153.5 ms | +1% | 400.5 ms | 209 ms | -48% | 1,368 ms | 584 ms | -57% |
| panel: start page ready, requests | 16 | 16 | +0% | 16 | 16 | +0% | 16 | 16 | +0% |
| panel: start page ready, bytes | 2,095 kB | 819.7 kB | -61% | 2,095 kB | 819.7 kB | -61% | 2,095 kB | 819.7 kB | -61% |

### Blocks in MinIO

| | 0 ms: before | after |  | 20 ms: before | after |  | 80 ms: before | after |  |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| pins: get | 0.015 s | 0.013 s | -13% | 0.290 s | 0.289 s | -1% | 1.07 s | 1.07 s | +0% |
| pins: publish | 0.061 s | 0.052 s | -14% | 1.03 s | 0.802 s | -22% | 3.80 s | 2.91 s | -24% |
| go: clone | 5.98 s | 2.01 s | -66% | 28.16 s | 2.53 s | -91% | 100.8 s | 4.82 s | -95% |
| go: clone, sent and received | 165.7 MB | 41.56 MB | -75% | 165.7 MB | 41.56 MB | -75% | 165.7 MB | 41.57 MB | -75% |
| go: get | 3.53 s | 0.801 s | -77% | 26.62 s | 1.64 s | -94% | 98.98 s | 4.07 s | -96% |
| go: publish | 9.66 s | 3.78 s | -61% | 19.18 s | 5.63 s | -71% | 62.98 s | 10.67 s | -83% |
| go: stored | 165.0 MB | 40.85 MB | -75% | 165.0 MB | 40.85 MB | -75% | 165.0 MB | 40.86 MB | -75% |
| go: objects | 18,736 | 106 | -99% | 18,736 | 105.5 | -99% | 18,736 | 107 | -99% |
| go: update10 | 0.595 s | 0.526 s | -12% | 3.22 s | 2.23 s | -31% | 10.60 s | 6.85 s | -35% |
| go: update10, sent and received | 1.66 MB | 1.20 MB | -28% | 1.66 MB | 1.20 MB | -28% | 1.66 MB | 1.20 MB | -28% |
| flask: clone | 10.32 s | 4.37 s | -58% | 119.6 s | 7.50 s | -94% | 437.9 s | 21.09 s | -95% |
| flask: clone, sent and received | 232.9 MB | 108.2 MB | -54% | 232.9 MB | 108.2 MB | -54% | 232.9 MB | 108.2 MB | -54% |
| flask: git clone | 0.589 s | 0.611 s | +4% | 0.605 s | 0.633 s | +5% | 0.588 s | 0.593 s | +1% |
| flask: import | 32.41 s | 14.18 s | -56% | 280.6 s | 18.52 s | -93% | 1,005 s | 31.77 s | -97% |
| flask: import, sent and received | 210.4 MB | 78.26 MB | -63% | 210.4 MB | 78.26 MB | -63% | 217.6 MB | 78.26 MB | -64% |
| flask: shallow | 0.136 s | 0.126 s | -7% | 0.957 s | 0.859 s | -10% | 3.36 s | 2.65 s | -21% |
| flask: stored | 207.7 MB | 75.52 MB | -64% | 207.7 MB | 75.52 MB | -64% | 207.7 MB | 75.52 MB | -64% |
| flask: objects | 26,633 | 5,699 | -79% | 26,630 | 5,699 | -79% | 26,629 | 5,699 | -79% |
| flask: stored / git | 16.43 x | 5.98 x | -64% | 16.43 x | 5.98 x | -64% | 16.43 x | 5.98 x | -64% |
| big: get | 3.84 s | 3.93 s | +2% | 4.36 s | 4.60 s | +6% | 11.71 s | 11.29 s | -4% |
| big: get, sent and received | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% |
| big: insert 1 KiB | 7.00 s | 2.68 s | -62% | 9.09 s | 3.70 s | -59% | 12.53 s | 6.55 s | -48% |
| big: insert 1 KiB, sent and received | 1,074 MB | 1.04 MB | -100% | 1,074 MB | 1.09 MB | -100% | 1,074 MB | 0.978 MB | -100% |
| big: publish | 6.18 s | 6.90 s | +12% | 7.56 s | 8.07 s | +7% | 10.37 s | 11.11 s | +7% |
| big: publish, sent and received | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% | 1,074 MB | 1,074 MB | +0% |
| big: range 1 MiB | 0.026 s | 0.028 s | +10% | 0.297 s | 0.279 s | -6% | 1.08 s | 1.01 s | -7% |
| big: range 1 MiB, sent and received | 2.14 MB | 1.81 MB | -16% | 2.14 MB | 1.67 MB | -22% | 2.14 MB | 1.77 MB | -17% |
| load: all x256 mixed | 1,241 /s | 1,263 /s | +2% | 1,076 /s | 1,215 /s | +13% | 769.6 /s | 845.1 /s | +10% |
| load: all x256 mixed, p99 | 1,708 ms | 2,239 ms | +31% | 1,108 ms | 785.9 ms | -29% | 1,290 ms | 1,312 ms | +2% |
| load: link x256 mixed | 746.9 /s | 758.5 /s | +2% | 647 /s | 732.9 /s | +13% | 466.6 /s | 510.3 /s | +9% |
| load: link x256 mixed, p99 | 285.9 ms | 372.0 ms | +30% | 804.8 ms | 366.1 ms | -55% | 1,430 ms | 1,470 ms | +3% |
| load: link x64 | 2,065 /s | 2,029 /s | -2% | 744.8 /s | 749.5 /s | +1% | 191.6 /s | 191.9 /s | +0% |
| load: link x64, p99 | 61.25 ms | 62.20 ms | +2% | 148.9 ms | 137.9 ms | -7% | 537.2 ms | 531.7 ms | -1% |
| load: publish x1 | 117.3 /s | 195.4 /s | +67% | 8.60 /s | 14.35 /s | +67% | 2.50 /s | 4 /s | +60% |
| load: publish x1, p99 | 13.20 ms | 7.50 ms | -43% | 137.8 ms | 72.50 ms | -47% | 496 ms | 330.4 ms | -33% |
| load: publish x256 mixed | 96.60 /s | 100.2 /s | +4% | 87.85 /s | 92.50 /s | +5% | 59.70 /s | 65.30 /s | +9% |
| load: publish x256 mixed, p99 | 715.6 ms | 503.3 ms | -30% | 599.3 ms | 870.1 ms | +45% | 659.9 ms | 1,412 ms | +114% |
| load: publish x64 | 480.1 /s | 552.8 /s | +15% | 462.8 /s | 521.2 /s | +13% | 151.8 /s | 244.8 /s | +61% |
| load: publish x64, p99 | 290.7 ms | 257.1 ms | -12% | 239.1 ms | 224.4 ms | -6% | 617.5 ms | 496.1 ms | -20% |
| load: unpin x256 mixed | 23.95 /s | 24.35 /s | +2% | 21.45 /s | 24.25 /s | +13% | 17.40 /s | 16.70 /s | -4% |
| load: unpin x256 mixed, p99 | 4,736 ms | 5,183 ms | +9% | 1,793 ms | 1,122 ms | -37% | 453.5 ms | 446.4 ms | -2% |

## The designs as built

- **Compression** (layout 4). Each block alone, zstd level 9 with a fixed dictionary of 16,787 bytes, written by hand. The label that the seal authenticates says whether a block is compressed, so nothing shows but its size. A block that would not get smaller is
  the very block it was before. The C library is pinned to the version, and the browser runs the same C as WebAssembly. If a later release compressed differently, nothing would be unreadable; files that did not change would be stored once more at their pin's next publish, and the
  stored vectors fail before such a release goes out.
- **Cutting.** A rolling hash with a table from the file's own key finds candidates, a keyed function ranks them and moves each by up to 256 KiB. Pieces are 512 KiB to 1 MiB, 768 KiB on average. Their sizes are sealed.
- **Packs.** Blocks of up to 64 KiB that arrive in one request go into objects of up to 4 MiB, in the form of a CAR file. The index says where each one is; that row is what makes a block exist, so removing it takes effect at once.
  A pack with removed blocks is written again after a minute, and within an hour; a takedown does it before it answers. A store on local disk keeps one file for each block.
- **The write path.** Publishes and unpins that wait at the same moment go into one transaction, each with a savepoint of its own, and small files are flushed in groups. An answer still comes only after the flush.
- **Round trips.** `POST /api/v1/blocks` gives up to 128 blocks in one answer. The app, `kunai get` and the git helper use it where the server is itself the block address.
- **Histories.** The git helper seals and writes ahead of the network, and clones into several packs that are indexed while the rest arrives (D332 to D334).

## Each requirement, and what shows it

| Milestone 0 | What shows it |
| --- | --- |
| Three profiles, between client and server and between server and MinIO | `scripts/net-bench.sh`: a relay for each side that holds every byte back by half the round trip (D309). Samples in [docs/bench/session-12](docs/bench/session-12) |
| Fuzzing `http` and `render` until 30 minutes are quiet, or three hours | Both ran the three hours: 10.9 and 4.6 million inputs, no crash, and still a new edge now and then ([docs/fuzzing.md](docs/fuzzing.md#what-was-run)) |

| A: compression | Test |
| --- | --- |
| Smaller, or left as it was; which one is inside the seal only | `text_gets_smaller_and_noise_stays_as_it_was`, `folders_get_smaller_and_split_where_they_did` |
| The same bytes on every machine | Vectors `layout_4_blocks`, checked by a second implementation (`vectors/check_v4.py`); `kept_memory_gives_the_bytes_that_new_memory_gives` |
| Old content readable, and its blocks used again | `what_an_older_kunai_stored_is_used_again`, `large_files_of_before_are_read_and_resealed` |
| A switch for each pin | `compression_is_a_switch_of_each_pin`, `the_account_pin_is_never_compressed` |
| A range reads only its blocks | `a_range_reads_only_its_blocks` |
| A block cannot open to more than a block | `a_frame_cannot_grow_past_a_block` |
| An unchanged file keeps its blocks | `unchanged_files_at_unchanged_paths_keep_their_blocks`, `a_history_is_sealed_as_its_files_are` |

| B: cutting | Test |
| --- | --- |
| An insertion changes the pieces near it | `an_insertion_changes_the_pieces_near_it`, `an_insertion_keeps_the_blocks_after_it` |
| Places depend on a key, and sizes say nothing | `another_key_cuts_elsewhere`, `sizes_are_spread_evenly`, `a_large_file_says_nothing_of_itself_in_the_clear` |
| The same cuts however the work is shared out | `parts_give_the_same_cuts`, `four_places_at_once_see_what_one_sees`, vectors `layout_4_cuts` |
| Flat memory, resume, round trips through git | `crates/kunai-cli/tests/big.rs` and `git.rs`, as before; the server's: `large_uploads_leave_no_memory_behind` |

| C: packs | Test |
| --- | --- |
| Each block by its hash, for our clients and a stranger's node | `small_blocks_share_an_object_and_nobody_can_tell`, `packed_blocks_are_read_where_the_store_alone_is_public`, `scripts/stranger.sh` with Kubo and packs |
| A removed block is gone at once, its bytes within the hour | `what_is_removed_leaves_its_pack`, `a_running_server_rewrites_a_pack_that_waited`, the alert `KunaiPacksWait` |
| Backup, restore, `fsck`, the hourly check | `a_backup_goes_into_either_kind_of_store_and_an_index_is_found_again`, `fsck_knows_packs` |
| A kill at any step | `a_kill_at_any_step_loses_nothing`, `a_pack_that_was_never_finished_goes` |

| D: the write path | Test |
| --- | --- |
| Nobody is told before the disk has it | `nobody_is_told_before_the_disk_has_it`, `nobody_is_told_of_what_was_lost`; session 11's `durable.rs` passes unchanged but for one test added |
| One publish's error is its own | `each_job_stands_and_falls_alone`, `a_group_is_written_and_a_failure_is_its_own` |

| E: round trips | Test |
| --- | --- |
| Many blocks in one request, and each still alone | `several_blocks_in_one_request`, `many_at_once_and_the_rest_singly`, `s12-together.cjs` |
| The first load | `pages_name_their_modules`, `the_apps_files_are_sent_small` |
| A history out of and into a far store | `a_history_arrives_with_few_questions_to_the_store`, `a_history_leaves_a_far_store_in_few_round_trips` |

## What was found on the way

- **A push of a history into a far store asked one question after the other** (D338), for the check, the records and the stream back. Only the full measurement at 80 ms showed it. The import went from 899 s to 31.8 s.
- **One reader who stopped reading could hold up all who wanted a block of the same pack,** for up to 30 s. It was made in milestone C, and a test for the point above found it.
- **The server kept memory that it no longer used,** more the more was uploaded: 370 MiB after 3 GiB, since milestone D. The memory column of the last measurement showed it, no test did. Now one does (`large_uploads_leave_no_memory_behind`, D339).
- **The index's log could reach 32 MiB,** since milestone D, when uploads and not publishes filled it (`the_log_stays_short_whoever_writes`, D340). `big-load.sh` found it.
- **`kunai pins --rebuild` on 10,000 pins did not end in six minutes** (D327): it looked for a number that it had. Now it takes some seconds.
- **A failed `fsync` ends the server** (D319). After one, Linux may say that lost pages were written.
- **The gateway test for removed blocks was a race** in the test: 5 of 144 runs failed on a busy machine, none of 300 since.

## Verified only offline

Distance is a relay on one machine: it holds bytes back and loses none, has no jitter and no limit on bandwidth. So these times are a lower bound for a real network of that distance. MinIO stood in for S3 and R2, Kubo ran in containers without the public network, and
the CDN rule was run in Caddy, not at a CDN. Chromium was the only browser.

## Checks that were changed, and why

- **Expected blocks and sizes of new content:** `size_caps` and `rule_tree` in `vectors.rs`, for layout 4. The vectors of the older layouts are unchanged and still read.
- **`big.rs`:** the file of 64 GiB, and `a_large_file_with_a_history`, whose bound counts pieces of 768 KiB on average where it had 1 MiB.
- **`direct.rs`** works out where pieces end with the pin's key, since they no longer end at each MiB.
- **Test data that compressed** was replaced by noise where a test is about sizes and limits (abuse, transfer, repos, e2e, data, git).
- **`what_a_pin_has_no_room_for…`** in `transfer.rs` sets the announced sizes itself; the `fsck` test in `data.rs` looks for blocks over 500,000 bytes, not a full MiB.
- **`versions_cost_what_changed`** counts a pack as one write (3, not 6) where packs are on, and one more delete.
- **Tests that look into the store** open it with its index (`Store::open_for_tests`), and damage a block through `damage_for_tests`, since it may lie in a pack. The e2e test with an old index names only the files that changed.
- **`removed_blocks_leave_the_store_before_the_purge`** waits for the purges of the unpin before it (the race above).
- **Browser tests:** `s7-panel` leaves the new `POST /api/v1/blocks` out when it counts what was posted; `s7-rekey` uses random digits and expects the message "up to 5.x MB is uploaded again"; `s8-blocks` uses random bytes, counts parallel requests by the browser's own clock,
  and tells apart a large block missing at the address, which the server never gives, from a small one, which it does.
- **`check-app`** accepts `modulepreload` lines, for scripts of the signed release with their hashes alone; the integrity test covers them.
- **`scripts/m6-e2e.sh`** failed for one link in 64, whose ID begins with "-": `basename` took it for an option.
- **`free_plan_refuses_the_scale_repository`** uploads the large files too (see the scale scripts above).
- **`scripts/stranger.sh`** adds 40 small files, and runs once with packs.

## What did not work as these instructions assumed

- **"A failing test first" was not kept everywhere.** Packs, the write path and `POST /api/v1/blocks` were built from the written design, and their tests came with the code. Their tests were then checked by breaking the code on purpose, which is weaker.
- **The baseline was not measured again in full after each milestone,** but for the parts the milestone was about. The table compares the start with the end.
- **The target for flask's size needs the dictionary:** without it the best was 6.14 times, at a level too slow to use.
- **The app has no switch for compression;** the CLI has it, and the app keeps to it (D324).
- **Batching the index was not what publishes were waiting for** (D320, D328): the store's flushes were at least half. Both had to change, and what remains are four flushes one after the other.
- **The panel was under a second before,** and is no faster now: 32 requests where there were 37, in the same time. It opens in steps that wait for each other, and saving requests inside a step saves nothing at six connections. What got faster is the first load.
- **A shared link's content shows no sooner than before** (142 ms at 20 ms). It needs 14 requests where it needed 9, as scripts are now asked for ahead, with the same 120 kB before the content; the whole page is 0.84 MB where it was 2.12 MB. The start page is ready in about half the time.
  The WebAssembly and the editor were already loaded only when needed (D260).

## What this says about the things not started

- **Differences between versions.** Of the 6 times git's size, a third is trees and version records, which are not text and hardly compress; the rest is each version of a file stored whole. Only differences would get below that, and then a removed version lives on in the next one, a link to
  one version has to open another, and an unchanged file can no longer be told by its hash.
- **Uploads straight to the store.** At a distance the upload now waits for the client's own link. The server's check of each hash and the packing both need the bytes on the server; an upload straight to the store would bring back one object for each small file.
- **A second server or another database.** Transactions are no longer the limit, flushes are. A second server writing to the same kind of disk would wait for the same four.
- **Deployment.** The order of the upgrade matters now: clients, then server; the CDN rule before packs.
- **Seed rotation.** The cutting key comes from the file's key, so a new seed cuts large files anew and uploads them once more. A re-key keeps the cuts until the file next changes.
- **A second writer.** Whoever writes needs the file's key to cut as the owner does, and has to be told whether the pin compresses, which is in the owner's note today. And a second writer is exactly who the size attack needs.
- **Pull requests.** The same: a stranger's text beside a secret in one file, merged many times. Compression should be off for a pin that takes them, or the default thought over again.

# Kunai iteration 2, session 11: a bad deploy, a lost key, a lost disk

What could be closed without a server and without a change of format. Branch `claude/nice-volta-lsbu7v`, from the default branch, which holds
session 10. Choices are D287 to D308 in [DECISIONS.md](DECISIONS.md). **No record, protocol or cryptographic construction was changed.**

All five milestones are built. What is short of what was asked:

- **`require-sri-for` no longer exists in any browser.** Its successor, `Integrity-Policy`, is sent; it covers scripts. WebAssembly and the folder worker have no header that would force a hash, so the app checks theirs itself.
- **Power was never cut.** The order of writes and flushes is read out of the server's system calls. A simulated cut (a scratch file system stopped without its journal) needs a mount that this sandbox refuses.
- **The phone is an emulation:** Chromium with its processor slowed down 4 and 6 times.
- **Nothing is signed for real.** The release key is the owner's to make. Until its public half replaces the placeholder, `install.sh` installs nothing, on purpose, and `check-app` reports every instance as unsigned.

## How to check it

```bash
scripts/setup.sh
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all      # or s11, this session's gate alone
```

**Result:** `scripts/verify.sh all` passed as one run on Linux, at commit `fac4f17`: exit 0, all 27 gates, in 170 minutes on 4 cores, from an empty `target/`. 402 tests in debug and 395 in release
(the seven that need kill points are left out there), and every browser test in both themes and at phone width. It took 22 GB of disk at the most; it asks for 25. Commits after that one change documents only.

It was not the first try. Three runs before it stopped, and what they found is fixed: `verify.sh all` ended without a word where nothing had been built yet; the canary's test wanted a kill point, which a release build does not have;
and two browser tests, `s11-ways` and `s11-app`, looked at the page a moment too early. Here `cgr.dev` cannot be reached, so MinIO ran as a program built from its source (`KUNAI_MINIO_BIN`), and `big.localhost` had to be added to `/etc/hosts`;
`all` now asks for that name before it starts.

**CI does not run.** GitHub still starts no job: "recent account payments have failed or your spending limit needs to be increased". Everything here was checked by `scripts/verify.sh` on Linux and by nothing else.

## What you have to do

1. **Make the release key** and put its public half in the two places that [docs/releases.md](docs/releases.md) names. No release can be installed before that.
2. **Turn on what is off:** the replica (`COMPOSE_PROFILES=replica` and a second bucket), `KUNAI_CANARY_SECS=300`, and Prometheus with `deploy/alerts.yml` and somebody it can wake.
3. **Read [docs/design-rotation.md](docs/design-rotation.md)** before the outside review is ordered: the reviewer should see it with the brief.
4. Settle GitHub's billing, or make the repository public.

## Each requirement, and what shows it

| Milestone 0 | Test |
| --- | --- |
| Re-key memory is flat. It was not the re-key but glibc, which stops giving large blocks back once one was freed | `rekeying_a_larger_file_takes_no_more_memory`, on two cores: 89 MiB for a 192 MiB file, 90 for 576. Made to hold every block: 404 and 861 MiB, and it fails |
| "Disk 90% full" counts as `df` does | `space_that_can_never_be_used_is_not_taken` |
| A store that is gone is a 503 and shows in health | `a_store_that_is_gone_is_an_error_and_not_a_missing_block` |
| `verify.sh all` in one run | Above. Temporary files go after each gate; it refuses to start with too little disk and prints what it took |
| Fuzzing. No crash and no hang: an hour each for `http`, `render` and `names`, 16 minutes for each of the other eleven ([docs/fuzzing.md](docs/fuzzing.md#what-was-run)). `http` and `render` still reached new code at the end of their hour | `the_corpus_runs_clean`, with 3,725 inputs more |
| kunai's own commits say so | `a_commit_kunai_adds_is_announced_and_signed_as_its_own` |

| A: a bad deploy can be seen | Test |
| --- | --- |
| A signed manifest, the build ID in the app, `kunai check-app` | `the_manifest_lists_every_file_the_app_serves`, `check_app_passes_what_was_signed_and_nothing_else` |
| A hash on every load | `every_load_carries_an_integrity_hash`, `s11-app.cjs` |
| Trusted Types, without a change of behaviour | `s11-app.cjs` |
| Signed releases, an installer that refuses others. `ssh-keygen` signatures: no service, no new tool | `scripts/install-test.sh`, `signatures_by_ssh_keygen_are_read` |
| The seed wrapped in the browser | `s11-app.cjs`. [What it does not stop](docs/threat-model.md#the-seed-in-the-browsers-storage) |
| HSTS, `Permissions-Policy`, CORP, robots.txt, a limit for headers | `the_browser_is_told_what_it_may_do`, `robots_are_kept_from_pins_and_links`, `a_request_with_large_headers_is_refused` |
| The CLI's files are the owner's alone | `the_config_directory_is_its_owners_alone` |

| B: losing a key | Test |
| --- | --- |
| A phrase of 24 words, checked, in the app and the CLI | `the_vectors_of_the_standard`, `a_new_key_comes_with_a_phrase_that_brings_it_back`, `s11-ways.cjs` |
| Several passkeys. **This did not exist:** one could be made, none listed or removed | `one_seed_has_several_passkeys_and_any_can_be_taken_away`, `s11-ways.cjs` |
| The number of ways back, with a warning at one or none | `s11-ways.cjs` |
| Rotation, and a key that writes one pin | [docs/design-rotation.md](docs/design-rotation.md), a design |

| C: losing the disk | Test |
| --- | --- |
| Litestream beside the server, optional, in Compose | `scripts/s11-replica-compose.sh`, `nothing_waits_for_the_replica` |
| The drill: disk destroyed under load | `a_disk_lost_under_load_costs_seconds` |
| Every durable write audited, four flushes added | `what_a_client_is_told_is_on_the_disk`, `a_restore_changes_the_index_in_one_step`; [docs/durability.md](docs/durability.md) |
| A store that stalls | `a_store_that_stalls_makes_requests_fail_soon_and_not_pile_up`, `a_publish_into_a_store_that_stalls_says_so_and_can_be_sent_again`; Kubo: `writes_do_not_wait_for_kubo` |

| D: knowing it works | Test |
| --- | --- |
| The canary | `the_canary_runs_each_step_and_leaves_nothing`, `the_next_canary_takes_away_what_a_kill_left`, `a_canary_that_fails_says_which_step` |
| The index against the store, each hour | `a_sample_finds_what_the_store_lost` |
| Alert rules, in a real Prometheus | `scripts/s11-alerts.sh`: 38 tests of 17 rules, and three alerts fired for a real reason |
| Proof of work | `a_pin_without_an_account_needs_work_and_one_answer_does_for_it`, `files_folders_versions_and_pushes_go_through`, `s11-work.cjs` |

## Measurements

**The disk drill.** Pins and share links made as fast as three clients can, then the disk is destroyed and the index restored from MinIO. Three runs, the last beside four fuzzers and with two more looks by `fsck`:

| | First | Second | Third |
| --- | ---: | ---: | ---: |
| Pins made before, and as many links | 389 | 235 | 209 |
| Lost | 4 links | 2 links | 9 links |
| Oldest thing lost, before the disk went | 0.47 s | 0.36 s | 0.83 s |
| Serving again after | 6.1 s | 3.6 s | 15.3 s |

No pin was lost, since pins can be read back from the store. A lost link answers 404 as one that never was, and its maker has to make another. On a real network the delay to the bucket is added.

**Proof of work**, average time: at 18 bits 0.2 s on this machine, 0.6 s at 4x slower, 1.2 s at 6x slower; at 20 bits 0.6, 2.6 and 4.8 s. The luck of the draw spreads it: one in twenty takes three times the average. 18 is what the documents suggest.

## What was found on the way

- **With a replica attached, every unpin stood the whole server still for five seconds.** Found by the drill. SQLite waits for readers before it empties its log, and Litestream always reads. It now waits a quarter of a second once, and leaves it to the sweep.
- **Litestream does not count its errors.** With its bucket gone, its error metrics stay at 0. The alert compares what the index did with what was sent.
- **`restore.sh --replica` could not write into a new volume.** Found by running the Compose drill for the first time.
- **Two threads of one program shared a temporary file** when they saved the CLI's state, since milestone A, and one of them failed. The full test run found it (`threads_that_write_one_file_do_not_disturb_each_other`).
- A deleted block could have come back after a power cut while the index had forgotten that it was to go; and a restored index could have had the old one's log played into it.

## Verified only offline

MinIO stood in for S3 and R2, a fake for a store that hangs, Chromium's virtual authenticator for passkeys, Chromium alone for browsers, a test key for the release key.
`check-app` ran against local servers only. Litestream, Prometheus and Kubo ran in containers on one machine.

## Checks that were changed, and why

- `rekeying_a_larger_file_takes_no_more_memory`: runs on two cores whatever the machine has, and allows less: 24 MiB of growth and 124 MiB in all.
- `m5-web`, `m6-links`, `m7-repo`, `s8-blocks`: they read the clipboard from a page of their own beside the app, because the new `Permissions-Policy` lets the app write there and not read.
- `e2e.rs` and `s5-shell.cjs` allow one inline block in a page, the import map with the hashes, if it is exactly the one whose hash the policy names. Any other still fails.
- `s5-screens.cjs` copied the browser's storage from one profile to another; the seed in it is sealed now, so it is put in as a seed.
- `s10-refs.cjs` also waits for the words about kunai's own commit.
- `a_name_that_is_far_too_long_costs_nothing`: names of 15,000 characters where it had 60,000, because an address that long is now refused by its length; that is checked beside it.
- `s11-app.cjs` puts an old build's seed into the storage while no page of the app is open, and `s11-ways.cjs` waits for the phrase to be hidden: both raced with the app.
- The dev profile keeps line tables only, for disk.

## What did not work as the instructions assumed

- A policy that *requires* hashes does not exist as such any more (above).
- `install-test.sh` needs the whole history: a shallow clone has to be deepened first (`git fetch --unshallow`).
- A server killed in the middle of a publish leaves blocks that nothing names. The disk drill first took a clean `fsck` for granted; it now checks that nothing else is wrong and that `--repair` removes them.

# Kunai iteration 2, session 10: a pin is a whole git repository

A pin now holds a complete git repository of one owner: branches, tags, merges, submodules, any other ref, and an existing repository
pushed with all of its history. Branch `claude/whole-repository-cbmole`, from the default branch, which holds sessions 1 to 9 and PR #3
(merged after session 9). Choices are D266 to D286 in [DECISIONS.md](DECISIONS.md); the design is
[History as a graph](SPEC.md#history-as-a-graph) in SPEC.md, which was written before the code.

All six milestones are built. **Two targets are not met.** A clone of flask's whole history takes 6.9 times as long as git's, not 5. And of 18 operations by the owner two are not within 10% of
what they were: the first publish of a small pin (15% slower at the median, on noisy samples) and one page (12%, 0.4 ms).

## How to check it

```bash
scripts/setup.sh
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all      # or s10, this session's gate alone
scripts/import-test.sh https://github.com/pallets/flask
```

**Result:** every gate passed on Linux on `634a07a`, and not as one run of `verify.sh all`. That run passed from lint to s7 (367 tests in debug, 361 in release, 14 fuzz targets) and stopped in s8:
kunai's own limit of a 90% full disk, which counts what this container may not use as taken, refused new pins with 25 GB left. After deleting build output, s8, s9 and s10 passed one after the other on
the same commit. What was committed after that is this report and four documents. (Earlier runs found test code that was behind the new formats; it is listed under "Checks that were changed".)

**CI does not run.** GitHub starts no job until the account's billing is settled, as in session 9. Everything here was checked by
`scripts/verify.sh` on Linux and by nothing else.

## The design as built

- **Versions form a graph.** A version names its parents by hash, as many as the commit has, and is found by hash. The number
  is the order of arrival; it is for display and for addresses. Nothing follows from two numbers being neighbours.
- **The head record carries the names.** It is signed by the pin's key, and has for each name a *handle* (16 bytes derived from
  the pin's root key) with the version it leads to, and one sealed list with the real names, tag objects and the default branch. The
  server sees how many names there are and which versions are tips. It cannot tell a branch from a tag.
- **How the holder of one folder's key finds what a link follows:** the link's grant holds the handle of that one name, sealed under the token.
  The reader looks it up in the signed list. They see that other handles exist, and nothing about them.
- **Writers take turns.** A head names the head it replaces. The second of two writers is refused, reads the new head, applies its own moves to it
  and sends again: fine for different branches, "fetch first" for the same one.
- **Nothing is lost.** What a forced push or a deletion leaves behind goes on a signed list (`kept`) in the same head. Only `kunai prune`
  and `kunai unpin` remove versions, each with a command signed for it.
- **Re-keying belongs to the pin, not to a branch.** The signed list of re-keyed paths holds on every branch: whoever builds a version, on whatever
  branch, first raises what is under an older key. So the old key opens nothing made afterwards anywhere. A branch that has not
  moved keeps its old tip, which the old key opens as before.
- **Only the head record and the versions names point at** (each with its root tree) are announced to IPFS. A stranger's node walks from a tip to its parents over HTTPS from
  the provider it found (session 8's route).
- **Old pins need nothing from their owner.** Records of schema 2 are read as they were signed, as a pin with the branch `main`. The first change puts a schema 3 head on top.
- **A history travels in few streams.** A push sends versions in batches and goes on where it was cut; a clone gets many versions in one
  stream, each block once.

New schema numbers: version record, head record and share-link grant are 3; the account pin's list is 2 where it holds branch or tag counts.

## Measurements

In full, with how to repeat them: [docs/performance.md](docs/performance.md#a-whole-repository). One 4-core cloud machine, loopback.

| flask: 5,607 commits, 1,738 merges, 69 tags, 4 branches | Result | Target | |
| --- | ---: | ---: | --- |
| Import to a new pin | 20.3 s, 138 MiB of memory | 10 min | met |
| Growth with the number of commits | 3.0, 3.6, 3.8, 4.2 ms a commit in four steps; the later ones change larger files | in step | met |
| Clone | 4.85 s against git's 0.70 s: **6.9 times** | 5 times | **missed** |
| Push of one new commit | 0.10 s | 2 s | met |
| Stored | 198.0 MiB against 12.1 MiB in git's pack: 16.4 times | none | |

| A 1 GiB file, three commits on two branches | Time | Memory | |
| --- | ---: | ---: | --- |
| Push | 17.4 s | 45 MiB | 1,030 MiB stored for the three versions |
| Shallow clone | 40.0 s | 121 MiB | 1,032 blocks read |
| Full clone | 98.6 s | 120 MiB | 3,083 blocks read, 4.2 GiB on disk: git has every version whole |

| Against the code before this session | Small pin | Go repository |
| --- | ---: | ---: |
| First publish | **+15%** | -15% (both sides vary from 4 to 10 s) |
| `kunai update` / `git push`, 10 files | +2% / +1% | +4% / +5% |
| `git push`, 10 commits | +6% | +8% |
| Clone / fetch / `kunai get` | +3% / -2% / -7% | -1% / +3% / -3% |
| Repository page / deep directory | -8% / -8% | **+12%** (2.9 to 3.3 ms) / +3% |

Every operation through a share link is within 10%. Of the 25 ms that a small first publish takes longer, 2 to 3 ms are ours (reading back the names); the rest is the upload, whose code did not
change and whose time varies by more than that from round to round with the old code alone.

## Each requirement, and what shows it

`names` and `account` are test files of `kunai-core`; `refs`, `git`, `big` of `kunai-cli`; `graph`, `data`, `transfer`, `kubo_queue` of `kunai-server`.

| Requirement | Shown by |
| --- | --- |
| **First:** the re-key memory check proves flatness, with headroom | `big`: `rekeying_a_larger_file_takes_no_more_memory`. With a re-key made to hold every block it fails |
| **Formats:** old records stay valid, an old pin is a pin with one branch, its links work | `names`: `a_pin_from_before_has_one_branch`; `data`: `data_from_the_start_of_this_session_is_brought_up_to_date`, on data and links written by an older kunai |
| **Names** never leave sealed data | `refs`: every byte its clients send passes a relay, and no name may be in it, nor in the server's files; `names`: `names_are_sealed_and_bound_to_the_record`; `s10-refs.cjs` for the browser |
| Every move is signed, and checked by every reader | `names`: the same test, with six kinds of wrong records that the owner signed |
| **A** Any number of parents; numbers are no line; addresses with numbers work | `names`: `a_merge_is_a_version_with_the_commit_id_git_gives_it`; `graph`: `numbers_and_links_over_branches` |
| Two pushes at once: other branches, the same branch | `refs`: `pushes_at_the_same_time` |
| A kill at each step | `refs`: `a_push_killed_at_any_request` (the client); `graph`: `a_kill_at_any_step_of_a_push`, `a_kill_at_any_step_of_a_prune` (the server) |
| Everything reachable is held; the rest stays and counts; prune alone removes it, signed | `refs`: `prune_removes_what_no_name_leads_to_and_nothing_else_does`; `graph`: `what_a_prune_is_refused_for`, `a_rebuilt_index_has_the_whole_graph` |
| Only tips are announced; a stranger walks from a tip | `kubo_queue`; `scripts/stranger.sh`, on Kubo 0.41.0 and 0.43.2 |
| Re-keying when branches differ | `names`: `a_rekey_holds_on_every_branch`; `refs`: `a_default_branch_from_before_a_rekey`, `a_link_to_a_branch_from_before_a_rekey` |
| Limits by plan | `graph`: `plans_limit_names_and_versions` |
| **B** The test matrix through two clones | `refs`: `branches_merges_and_tags_through_two_clones` (branch, merge with and without fast-forward, octopus, criss-cross, plain, annotated and signed tags), `forced_pushes_and_the_default_branch` (both kinds of branch, delete, rename), `a_branch_whose_base_the_remote_lacks_and_unrelated_ones`. Each push also goes to a plain bare repository, and names and objects must be the same; every clone passes `git fsck --full --strict` |
| Signed commits keep their IDs | `refs`: `signed_commits_and_odd_ones_keep_their_ids` |
| A fetch takes only what it needs | `refs`: `a_fetch_takes_what_it_lacks_and_no_more`, which counts versions and blocks |
| `--depth` and deepening, with no change of format | `refs`: `shallow_clones_deepen_and_push` |
| Submodules | `refs`: `submodules_are_pointers`; `names`: `a_submodule_is_a_sealed_pointer` |
| Notes and invented refs | `refs`: `other_refs_round_trip_and_are_fetched_when_asked` |
| A large file in history, in flat memory, unchanged pieces once | `big`: `a_large_file_with_a_history` |
| **C** All of a history to a new pin, resumed after a cut | `refs`: `an_existing_repository_goes_to_a_new_pin`; `git`: `a_new_pin_starts_with_a_whole_history`; `scripts/import-test.sh` compares every ref and object |
| **D** Links that follow a branch, a tag, a version; deleted means ended; curl | `refs`: `links_follow_a_branch_a_tag_or_a_version`, `a_share_link_shows_one_branch` |
| `--branch`, `--tag`, `--version`; `kunai branches`, `kunai tags` | `refs`: `commands_take_a_branch_a_tag_or_a_version` |
| **E** Switcher, tags, history with merges, compare, what a link follows, no name in a request, both themes, phone width | `tests/browser/s10-refs.cjs` (12 checks) |
| The list of pins shows branches and tags | The same; `account`: `a_repository_is_listed_with_its_branches_and_tags` |
| **F** Mirroring | [docs/mirroring.md](docs/mirroring.md), [the example](docs/examples/kunai-mirror.yml); `refs`: `the_mirroring_example_mirrors` runs the push line of that file |

## Screens with no artboard

The canvas has none for branches. These follow the look of the nearest one (pictures come from `KUNAI_SCREENS=<dir> scripts/browser-test.sh tests/browser/s10-refs.cjs`):
the branch and tag switcher; the count beside it; the history of a branch with merges marked; the compare page; "What it follows" in the link form; "No such branch or
tag"; and the counts in the list of pins. An address for "this file on this branch" is `/p/<pin>#@<branch>/<path>`: a browser never sends
what is after the `#`, so an owner can send it to their other device and the server sees a visit to the pin (D285).

## What did not work as the instructions assumed

- **The clone target is missed.** See the numbers. What was tried is in D284.
- **The last measurements cannot be compared with.** Session 8's were taken on a 14-core Mac. The default branch's code and this one were measured in turns on this machine instead.
- **The reserved form for submodules could not be used.** It put the commit's ID in the clear part of a tree block. It is a sealed block now (D273). Nobody ever wrote the old form.
- **The first real repository was refused.** flask's history holds five trees with an old, odd file mode. kunai now keeps it (D283). A client from before this session cannot open such a tree.
- **A link made after a re-key cannot check its first commit by itself,** because a commit's ID covers its parents, which that link may not read. The version now says what those IDs are, and the clone is shallow there (D276).
- **A re-keyed branch gets one more commit, made by kunai,** when it becomes the default or is shared before anybody has pushed to it (D277).
- **The mirroring workflow cannot run yet.** kunai's repository is private and has no release, so a runner has nothing to install. Its push is tested here, not on GitHub.
- **A tip's root tree is announced too,** beside the tip itself, as before this session, so that a gateway finds the files.

## Bugs found on the way

- `kunai` commands did not take the `kunai://` address that `kunai new` and git use.
- `history --path` and `diff` compared a version with the number before it, which can be on another branch (D281).
- A command that listed an own pin read its head and record twice.
- `git push` started six `git` programs where it had started two. It starts one (D286).

## Checks that were changed, and why

- `big.rs`: the re-key check measures growth instead of one limit (D266), as asked.
- `git.rs`: `a_new_pin_starts_from_one_commit` is now `a_new_pin_starts_with_a_whole_history`; `refused_pushes_publish_nothing` no longer expects merges, tags and second branches to be refused;
  `push_after_the_latest_version_was_removed` follows the new rule; `a_push_of_several_commits_is_one_batch` counts one request more, for the names; `clone_and_fetch_by_stream` expects one stream for two versions (D284).
- `transfer.rs`: a batch may start a pin; one whose first version is left out is 400 and not 409.
- `e2e.rs`: the cap of a head record is 1 MiB. `repo.rs`, `vectors.rs`: records that must be of schema 2 say so.
- `kubo_queue.rs`, `e2e.rs`, `repos.rs`, `scale.rs` with a real Kubo, and `m3-e2e.sh`: they expected Kubo to hold every version. They now check that it holds the tip and
  does **not** hold an older version. `m3-e2e.sh` puts the older record in Kubo itself where it plays a node that has fetched the whole pin.
- `browser-test.sh`: the server of `s10-refs.cjs` allows more changes to one pin in a row (`KUNAI_RATE_PIN_BURST`). The test pushes, makes links and re-keys one pin within seconds, and ran into the limit.
- The fuzz targets did not compile with the new formats, which only the full gate showed. They do now, and a target for the sealed names is new. The run was 30 seconds a target, not the 11 minutes of session 9.
- `account.rs`: "newer than I know" is schema 3 now. `names.rs`: a name that is gone reads as a link that ended.
- `refs.rs`: `a_fetch_takes_what_it_lacks_and_no_more` was written against one stream per version and now counts versions and blocks, which is stricter.

## Verified only offline

- One machine, loopback, offline Kubo. MinIO was built from its source at the version `scripts/minio.sh` names, because this network does not reach the image's registry. `stranger.sh` is a closed network of its own with a real DHT of a few nodes.
- No GitHub runner, no public gateway, no CDN, no browser but Chromium, and phone width instead of a phone.

## What this says about the things not started

- **A second person who pushes to a branch.** Three things are tied to one key today, and all would have to change.
  *Signing:* versions, the head record and the IPNS record are signed by the pin's key, and every reader checks that. A second writer needs a key of their own, and the head
  a signed list of who may move which handle; versions would carry their author's key. *Order:* IPNS has one key, so either the owner's device
  countersigns, or the instance keeps a log of moves that readers replay, and then it can withhold one. *Reading:* a writer has to build trees, so
  they need the keys of the paths they change, and the names key to merge names. Re-keying then has to reach them. What helps already: `replaces` makes any two writers take turns, a
  move is "this name from A to B", and handles let a rule speak of a branch without naming it to the server.
- **Forks between owners.** Blocks are sealed under the pin's own keys, so a fork stores everything again. A fork that shares blocks needs a
  way to name another pin's version as parent together with the key for it. The commit IDs would already match.
- **Pull requests.** Need a fork, or a second writer for `refs/pull/*`. The compare page is the reading half: it works on any two versions the reader has keys for.
- **Review and issues.** Comments must point at a commit and path, which are sealed; so they are sealed content too, by several authors: the second writer again.
- **CI hooks.** The server knows that a handle moved and could say so without a name. A runner needs a seed or a link to read; a link that follows one branch is enough and can be ended.
- **Merging or editing in the browser.** The browser already seals, signs and brings one branch up to date after a re-key. A merge needs the merge base (the walk is there) and a three-way merge of text.
- **Compression between versions.** This is what the stored size below says: git's pack is 16 times smaller. It must happen before sealing, and a delta
  against another version ties the two together: prune, unpin and links to one version would all have to follow it.
- **Packing small blocks.** Most of a clone's time is per block (hash, open, one row, one read), not per byte. flask has 26,617 blocks of 7.6 KiB on average. Packs
  would help a clone more than compression would, but a pack that spans paths breaks sharing one folder, and one that spans versions breaks storing a file once.

## What you need to do by hand

1. Settle GitHub's billing, or CI stays off. The new gate is in the matrix.
2. Set `names_per_pin` and `versions_per_pin` in your plans file. The numbers in `deploy/plans.example.toml` are guesses. A repository with 5,600 commits needs as many versions.
3. A server of this session refuses old clients that push to a pin with branches. Upgrade the CLI and the server together, the server first.
4. Everything open in session 9 stays open, above all a review of the cryptography. [The brief](docs/crypto-review-brief.md) now covers handles and sealed names too, with a ninth question.

# Kunai iteration 2, session 9: production hardening

kunai can now be put in front of strangers to try, and nobody has done so yet. This session added no feature for a reader or a
writer. It added limits, tools for the operator, migrations, backup and restore, measurements, and a list of what is left.
**Start with [docs/production-readiness.md](docs/production-readiness.md):** every known gap with its status, and the ten
things most likely to hurt in the first month. Branch `claude/vibrant-goldberg-u165s5`, from the end of session 8. No protocol or
record format changed. Choices are D227 to D263 in [DECISIONS.md](DECISIONS.md).

## After the session: the new frame is merged

The branch `claude/local-ui-and-setup` (PR #3: one sidebar, a search box over the page, dropped files, `scripts/local.sh`) is merged
with this session's work, and its pictures in `docs/screens` are new. Two things were found on the way:

- `kunai links | head` could end in a panic message. It ends quietly now (D264; `cli`: `a_reader_that_leaves_ends_the_command_quietly`,
  seen failing first).
- Tests that start a server could take another process's listener for it (D265). Only tests were affected.

Every gate passed on Linux, and not as one run of `verify.sh all`: all but s9 on `67095b2`, where s9 failed on the second point.
That was fixed in `3ee1618`, which changes only code that tests use, and there lint, debug, s4, s6 and s9 passed. CI has checked none of it.

## How to check it

```bash
scripts/setup.sh
```

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/verify.sh all
```

`scripts/verify.sh s9` runs only this session's gate. `verify.sh` needs Docker, Node, Playwright and Go.

**Result:** `verify all: passed`, on commit `e666e6f`, the last one with code (Linux, 70 minutes, 529 checks, none
skipped). Seven earlier runs of it did not get there. I stopped three to fix something that CI had found; four
stopped at a failure: a full disk of this machine, two tests that failed now and then, and a defect of the app (a second click
that was forgotten). Three
things were particular to this machine: the server under test took pins until its disk was 99% full, not 90%; MinIO was a binary
and not the Docker image; `big.localhost` was in `/etc/hosts`.

**CI:** no run was green from end to end, and **CI does not run now.** GitHub refuses to start jobs until the account's payment or
spending limit is settled. I used about 3,100 minutes this session, 300 for each full run. The last run that started (`0c56f1d`)
passed 24 of 25 jobs, and the 25th, the release tests, had passed on the four runs before it. The commits since then
passed on Linux here and not in CI.

## What the numbers say

One server with 4 cores, which also ran the clients, on loopback, local blocks, offline Kubo. All tables: [docs/scaling.md](docs/performance.md).

- **The first thing to give out is the one writer of the database:** about 780 publishes a second (620 before). Link reads reach 5,400 a second (2,600 before).
- **50 million held blocks** make a 24 GiB index. Reads do not feel it, writes halve.
- **Kubo takes about 300 versions a second.** A million versions took 58 minutes, and Kubo then used 2.4 GiB of memory.
- **Republishing 100,000 IPNS records** takes 28 s offline. On the public DHT it may be the first real limit; nobody has measured it.
- **5,000 commits** clone in 10.8 s and push at the same rate, all linear. A shallow clone is not needed.
- **An unpin is slow on a saturated server:** half take over 0.9 s with 256 clients at once. Up to 64 clients, 95 of 100 take under 0.11 s.
- **The app's 120 MB are Chromium's:** an empty page takes 90 MB. `/pins` and `/about` went down by 5 to 7 MB, the editor by nothing.

## Each requirement, and what shows it

`abuse`, `hostile`, `data`, `operator`, `check`, `repos` are test files of `kunai-server`; `big`, `waiting`, `git` and `cli-hostile` (its `hostile`) of `kunai-cli`.

| Requirement | Shown by |
| --- | --- |
| **0** Memory of the CLI is measured on Linux, and still catches a regression | `big`: `the_measurement_sees_the_child_and_not_the_test`, and the two tests that failed. With a CLI made to hold the file whole they fail |
| Kill-point tests are skipped by name in release | `verify.sh release`: ignored, with the reason (D228) |
| The CLI says that it waits, and gives up | `waiting` |
| Failed purges are retried from a durable queue; `/healthz` shows them | `operator`: `a_failed_purge_is_kept_and_sent_later`, `a_refused_url_does_not_hold_up_the_rest` |
| `/healthz` tells the public two things | `operator`: `healthz_tells_the_public_two_things` |
| **A** CI, split into fast and slow | `.github/workflows/ci.yml`: one job for each gate of `verify.sh` |
| `cargo audit`, `cargo deny`, clippy, fmt | `verify.sh deps`, `verify.sh lint`; the policy is [docs/dependencies.md](docs/dependencies.md) |
| **B** Threat model, reviewer's brief, SECURITY.md | [threat-model](docs/threat-model.md), [crypto-review-brief](docs/crypto-review-brief.md) (its vectors are run by the tests), [SECURITY.md](SECURITY.md) |
| Every route: who may call, replay, skew, sizes, time, slow senders | `hostile` (16 tests) |
| Names and words from a server or a pin | `cli-hostile` (3 tests) |
| Forwarding headers | `hostile`: `a_forged_forwarding_header_does_nothing` and the three after it |
| Fuzzing: 13 targets, 11 minutes each, corpus kept, a short run in CI | [docs/fuzzing.md](docs/fuzzing.md), `verify.sh fuzz` |
| No panic on untrusted input | The server does not compile with `unwrap`, `expect`, `panic!` or indexing outside tests (D243) |
| **C** Limits for pins without an account, the lifetime, accounts required, reports, operator tools, removals | `abuse` (17 tests); that none lets the server read a pin: `none_of_this_lets_the_server_read_a_pin` |
| **D** Migrations, safe to interrupt | `data`: `data_from_the_start_of_this_session_is_brought_up_to_date`, `a_migration_can_be_cut_short_anywhere` |
| Backup, restore, the drill | `data`: `a_restore_drill_with_everything_lost`, `…_with_the_store_left`, `a_backup_in_a_bucket`; `m7-compose.sh`. What is lost and what a client is told: [self-hosting](docs/self-hosting.md#restoring) |
| fsck | `data`: `fsck_finds_damage_and_repairs_what_it_can` |
| Shutdown | `data`: `a_server_that_is_stopped_leaves_nothing_half_written`, `a_slow_client_does_not_hold_up_a_stop` |
| **E** Load tool, ceilings, scaling | `tools/kunai-tools` (`kunai-load`, `kunai-synth`), [docs/scaling.md](docs/performance.md), samples in `docs/bench/one-server` |
| Cheap fixes | `repos`: `an_unpin_waits_for_its_own_blocks_alone`, `unpins_at_once_each_wait_for_their_blocks`; `git`: `a_long_history_is_read_ahead` |
| The page's memory | `tests/browser/s9-memory.cjs` |
| **F** Metrics | `operator`: `metrics_count_what_happens` |
| Logs hold no secret | `check`: `the_log_holds_no_secret_whatever_is_asked`. With the real path logged on purpose it fails |
| `kunai-server check` | `check` (4 tests), `m7-compose.sh` |
| Releases and the installer | `scripts/install-test.sh`; Linux binaries built and started here |
| Runbooks, and documents that match the code | `scripts/docs-test.sh` |
| **G** Readiness report | [docs/production-readiness.md](docs/production-readiness.md); `docs-test.sh` checks that each test it names exists |

## What did not work as the instructions assumed

- **The install command cannot work for a stranger yet.** The repository is private and has no release. The README and the app name
  the real command; it works once you make the repository public, merge to the default branch and push a tag.
- **The release workflow has never run,** because that needs a tag. The Linux part ran here by hand. No Mac binary was ever built.
- **A client's peak memory cannot be read from its parent on Linux** as the test did it: the kernel counts the parent's memory at the fork (D227).
- **"Removed after a lifetime if never opened through a link"** needs the server to remember that a link was used. It keeps the minute of the last use, which it had already.
- **A report has to hold the link's token,** or the operator could not open it. It is the one place where the server keeps one, until the report is closed (D249).
- **50 million blocks were 50 million rows,** without 50 million files beneath them.
- **A longer write-ahead log is not free.** It gave an eighth more publishes and broke a disk target of session 8. The gate caught it, and it was taken back.
- **The purge of an unpin stays the slowest path under load.** The first fix, each unpin for itself, was measured and did not help a mixed load. The second shares the deletion (D258).

## Bugs found on the way

- A tree nested without end stopped the server; sums of declared sizes overflowed; numbers too large for the index were not refused.
- A signed claim could be sent again and undo what came after it.
- One sealed block could open as two texts under two keys. Readers now refuse it, with no change of format (D244). It costs up to 57% more time to open 1 MiB (1.6 to 2.5 ms).
- File names could send commands to a terminal.
- Reads waited for writes on one database connection.
- The public address answered before the operator's address was there. CI found it.
- Compose restarted kunai before Kubo (D255).
- Removing a saved link asks for a second click, and forgot that it had asked when the list was drawn again in between (`s7-panel.cjs`).
- A page could read more than six blocks at once when the list of pins was read beside it. CI found it, on a slow machine (`s8-blocks.cjs`).

## Checks that were changed, and why

- `big.rs`: how memory is measured. The limit is the same.
- The kill-point tests are ignored in release builds, by name. They run in debug, which CI and `verify.sh` also run.
- Tests and scripts that read detail from `/healthz` ask the operator's address.
- Links and addresses of a removed or denied pin answer 410 where the tests expected 404.
- `m7-compose.sh`: expects the operator's port on 127.0.0.1, restores with `restore.sh`, runs `check`, reads JSON logs.
- The client-address test in `e2e.rs` names a trusted proxy, since none is trusted by default.
- `direct.rs`: 17 requests at once are allowed, not 16: sixteen ahead of the reader and the one it waits for. `check-block-url` also tries `meta/layout`.
- `kubo_queue.rs`: the stand-in Kubo stops counting a put that kunai has given up on.
- `m0-rollback.sh` restores with `--exact`, because a plain restore now moves versions on so that clients do not see a rollback (D253).
- `bench.py`, `big_load.py`, `many-pins.sh`: they lift the limits for pins without an account. `big-load.sh` says so when `big.localhost` does not resolve, as in this container, where I added it to `/etc/hosts`.
- Browser tests (`lib.cjs`) accept a refused publish (409) if a later one was taken. Two pages that write the account's list at once
  meet like this by design, and the browser prints it as an error. `s9-left-page.cjs` makes it happen, and shows that any other 409 still fails.
- `cli.rs`: the length of a link's life may be up to 5 s short of 7 days, since the CLI reads its clock twice. It failed when a second passed in between.
- `staging.rs` compares the time that a quarter of the requests beat, not the median, with the same limit. A busy disk failed it in CI.
  With the disk kept busy it passed 15 of 15 times; with the fault it is there for put back, it failed 5 of 5 (90 ms against 5).
- Tests of the server take the operator's port from outside the range that the system gives to connections; another one had taken it.
- `install-test.sh`: tests two ways to install, and bad downloads. `stranger.sh` uses python3 in place of `sqlite3`. `s2-git.cjs` tries its cleanup again.

## Verified only offline

- No CDN, R2, public DHT, Safari, Firefox or phone. Cloudflare was a stand-in, R2 was MinIO.
- Power loss was a killed process. The alert rules were not run in a Prometheus. The runbooks for a leaked key and a compromise were written, not practised.
- All speeds are loopback speeds.

## What you need to do by hand

1. Settle GitHub's billing or spending limit, or make the repository public, where CI costs nothing. Then run the workflow once on this
   branch. If 300 minutes a push are too many, let the slow jobs run for pull requests only; I kept every push, as you asked.
2. Put an address in `SECURITY.md` in place of `[CONTACT EMAIL]`.
3. Make the repository public and push a tag, or the install command stays wrong. Watch the first release run, above all the Mac one.
4. Get the cryptography reviewed. The brief is ready; its eight questions are the ones I could not answer.
5. Ask a lawyer what your country asks of a host, before the first report comes.
6. Set the numbers in the plans file. The defaults are guesses.
7. On the first real server do steps 5 and 6 of [the deploy runbook](docs/self-hosting.md): the cache rules and the client addresses.

# Kunai iteration 2, session 8: one block store

kunai's own block store is now the only copy of content, small or large. Every block has an
HTTPS address made from its hash, on the server or on a public address of the store itself, and
everyone who holds a key reads blocks there and decrypts at home. Kubo keeps no content: it
announces where it is. Files of 64 GiB fit, are never held whole, and an upload that was cut goes on where
it stopped. Milestones A to F are built, on branch `claude/one-block-store-v2`. No record format
changed. The store's object names did: a store or an index made by an earlier kunai is refused by name.
Choices are D200 to D226 in [DECISIONS.md](DECISIONS.md); the design and the research are in
[SPEC.md](SPEC.md) under "The block store" to "Kubo follows".

## How to check it

```bash
scripts/setup.sh
```

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/verify.sh all
```

`scripts/verify.sh s8` runs only this session's gate. It needs Docker, and Go for IPFS's conformance tests.
On a machine where kunai already runs, set `KUNAI_IMAGE` to another name first, so that the Compose test
does not replace your `kunai:local` image, and `KUNAI_KUBO_CONTAINER`, `KUNAI_KUBO_RPC_PORT` and
`KUNAI_KUBO_GW_PORT` for the test Kubo.

**Result:** `verify all: passed`, on commit `b68a435`, the last one with code (17 minutes, 478 checks, none
skipped), on a Mac. Three earlier runs stopped at a failure, and the later gates, run one by one, showed more. Three were this
session's: a gate that named a test milestone B had removed, a wrong argument in the new gate, and a test that
expected every file in memory. The others were scripts that only ran on Linux or only on the default ports.

## What the research found

**Question:** can an operator make blocks behind an HTTPS address findable on the public IPFS network
today, without a node that stores them? **Yes, nearly: with a node that stores three small blocks a version.**

- Released Kubo fetches blocks over HTTPS from providers that announce such an address, by default since 0.36.
- `Addresses.AppendAnnounce` lets kunai's Kubo announce the block address as its own. That is a stock setting.
- Kubo refuses to announce a block it does not hold. So it holds, and announces, the version record, the
  head record and the root tree. A client that has found one of them asks the same address for what is beneath,
  so announcing every block is not needed.
- The other ways do not work today with released software: IPNI needs a publisher that no Kubo
  has; no public router was found that takes announcements from everybody; an HTTP server cannot put itself into the DHT.
- **Bitswap must be off on kunai's Kubo.** With it on, a stranger that was already connected asked over
  Bitswap for blocks that are not there and never tried HTTPS.

**A stranger's node can** resolve a pin's name and fetch every block of it over HTTPS, checked by hash.
**It cannot** find a lone inner block by its CID, and a client that speaks only Bitswap (Kubo before 0.36)
gets nothing. All it ever gets is ciphertext and signatures. The table of routes, with links, is in SPEC.md,
"Finding a pin on the IPFS network".

## Each requirement, and what shows it

`gateway`, `kubo_queue`, `repos`, `transfer` are test files of `kunai-server`; `direct`, `big` of `kunai-cli`.

| Requirement | Shown by |
| --- | --- |
| **A.** Blocks by CID as the trustless gateway specification says, CAR of a block, caching, nosniff | `gateway`: `a_block_by_its_hash` |
| IPFS's conformance tests | `scripts/gateway-conformance.sh`: the server passes **12 of the 12** that apply; MinIO's own address, with nothing in front, **9 of 12** (it misses the file name asked for with `?filename=`, twice, and the `X-Ipfs-Roots` header) |
| The store's own address answers the same requests | the same script; `direct`: `blocks_come_from_the_block_address` |
| Nothing but blocks and signed records is reachable there | `kunai-server check-block-url`; `gateway`: `the_block_address_can_be_checked` |
| Tests against an S3 store as well as the local one | gate `s8`: the server and CLI suites run with MinIO |
| Removal deletes from the store, then purges, before the answer | `gateway`: `removed_blocks_leave_the_store_before_the_purge`; `repos`: `a_large_pin_is_gone_when_its_unpin_answers` |
| **B.** A stock node, told only a pin's name, fetches all of it | `scripts/stranger.sh`, with Kubo 0.41.0 and 0.43.2 as the stranger |
| Kubo's disk does not grow with content | `kubo_queue`: `kubo_stores_no_content` (0.7 MB for 67 MB published) |
| The queue survives a kill at any step | `kubo_queue`: `a_kill_at_any_step_loses_nothing` |
| **C.** The server sends records only during a `kunai get` | `direct`: `blocks_come_from_the_block_address`; `s8-blocks` in the browser |
| A range fetches only its blocks | `direct`: `a_range_reads_only_its_blocks` |
| A block that does not match its hash is refused on every path | `direct`: `a_block_that_does_not_match_is_refused`; `s8-blocks` |
| Large files behind a link: 413 and the command; ranges | `direct`: `a_large_file_behind_a_link_is_read_with_the_cli` |
| **D.** 64 GiB, no block over 1 MiB | `big`: `a_file_of_64_gib_has_small_blocks_only` (a made-up tree with real lists, not 64 GiB of data). The format already allowed it |
| No whole file in memory | `big`: `a_large_file_is_never_held_whole`, `git_moves_a_large_file_in_pieces`: 192 MiB file, limit 160 MiB |
| An upload that was killed goes on | `big`: `an_upload_goes_on_where_it_was_cut`; `scripts/big-load.sh` |
| The app shows a name, a size and the command | `s8-blocks` |
| **E.** Refused from the declared size, before the bytes | `transfer`: `a_declared_size_over_the_plan_is_refused_before_the_bytes` |
| And as bytes arrive | `transfer`: `what_a_pin_has_no_room_for_is_not_staged` |
| The example tier; free and pro unchanged | `transfer`: `the_example_plans_file`; [deploy/plans.example.toml](deploy/plans.example.toml) |

## Measured

On a 14-core Mac with other work running, client and server on one machine. Everything is in
[docs/performance.md](docs/history/performance-sessions-3-to-8.md#one-block-store).

| Target | Result | |
| --- | --- | --- |
| Medium repository: every operation within 10% of session 6 | from 7% faster to 2% slower; both versions measured in turns on this machine | **met** |
| Server sends under 1% of the file for a `kunai get` | 397 bytes of 5 GiB | **met** |
| Server memory flat, under 512 MB | 202 MiB at most with 5 GiB, 168 MiB with 0.5 GiB | **met** |
| Server disk grows under 1% of the file | 0.23% | **met** |
| A resumed upload sends again under 1% of what was stored | 0.04% | **met** |
| 1 MiB at a random offset in under 1 s | slowest of 30: 0.06 s | **met** |
| A 20 GiB file | **not run**: it needs 60 GiB, and 43 GB were free | not measured |

- 5 GiB through MinIO: up at 126 MiB/s, down at 251 MiB/s. **MinIO in Docker is the limit in both
  directions:** without kunai it took 135 and gave 251 MiB/s.
- With a local store the server took 749 MiB/s, and a download was limited by one core of the client.
- Disk for the medium repository after all operations: 479 MB, 954 MB before.
- **A first publish of many small files into MinIO is slow:** 11.8 s against 3.9 s into a local store, because each of
  18,700 files is its own request. Real R2 is further away. Small blocks in packs would fix it; not built.

**Is sending blocks straight to the store worth building? Not for speed, and not yet.** The server
spends about 3 s of CPU per GiB and passes on some six times what a 1 Gbit/s link carries. It costs the server's bandwidth,
each byte once in and once out. It starts to pay when the server's link is full or its traffic is billed.
The price: the server would no longer see blocks before they are stored, so it would have to
read them back or trust the store's checksum before a publish.

## Removed or simplified

Recursive pins and `pin/update`, garbage collections in Kubo with their schedule, `kunai-server collect` and
`restore-store`, `kubo_withheld`, `kubo_gc` in `/healthz`, and `KUNAI_DENY_PURGE` (a takedown always deletes).
The queue stays, with three kinds of work: put, drop and IPNS. **The block store now needs a backup of its own:**
Kubo is no second copy any more.

## What did not work as the instructions assumed

- **"Kubo stores no content" has an exception by design:** a pin's root tree (names, sealed) and its records.
- **"At once" for a very large removal.** An unpin deletes for up to 20 s before it answers and leaves any rest to
  the background; the server refuses those blocks meanwhile, a public address of the store does not. 5 GiB
  took 0.5 s.
- **MinIO's images are gone** from Docker Hub and quay.io. The tests use Chainguard's build, pinned by digest.
- **R2 has no bucket policy.** Without the CDN rule in docs/self-hosting.md, `removed/<pin>/<n>`
  would be readable by name: pin IDs and version numbers, no content.
- **git hands out a blob only from its start,** so a push of large files needs that much free disk for a temporary copy.
- **Re-keying a large file reads it twice** at the source.
- **A size declared by an old or changed client may be missing or untrue.** Totals are checked again as bytes
  arrive; the size of one file inside ciphertext is known only at the publish.

## Tests changed, and tests not seen failing

- `unpinned_version_leaves_kubo` is gone: it tested that content leaves Kubo, where it never is now. `kubo_queue` checks the records.
- `plans_limits_and_downgrade` stages less: its large file is now refused before it is stored, and the test says so.
- The core of milestone A to F was seen failing first. Not seen failing: `uploads_finish_with_little_memory` was made
  stricter after the code, and the checks inside `big-load.sh` and `stranger.sh` were written with what they measure.

## Bugs found on the way

- A reader that met a publish got a 404 for the head that had just been replaced (also in session 7's code). It asks again now.
- `kunai unshare` refused IDs that start with `-`.
- A block that the store failed to delete was forgotten. It stays queued now.
- 64 uploads at once could hold 1 GiB of server memory. They share 192 MiB now.
- `reindex` gave up on every pin at the first missing record.
- `s5-screens`, `s5-memory`, `m6-e2e.sh`, `many-pins.sh`, gate 2 and the scale test did not run on a Mac or beside a running
  kunai. They do now. `many-pins.sh` also counts blocks, which no longer come from `/api/`; its targets are still met.

## Stubbed or incomplete

- `kunai publish <file>` of a large or binary file makes a folder with that one file; there is no pin of a bare large file.
- The server's batches without a stream (`POST /api/v1/stage`, 16 MiB each) are bounded by connections, not by the shared memory.
- A purge that fails is logged and not retried.
- `cargo clippy -D warnings` is still no gate.

## Verified only offline

- **No public IPFS network, R2 or CDN.** The stranger's node ran on a closed Docker network with its own DHT and a
  test certificate, which it was told to accept; nothing else about it was changed.
- The Cloudflare and R2 instructions are written from their documentation.
- Speeds are loopback speeds. A real network adds its round trips.

## What must be checked on a public server

To prove that a stranger's IPFS node can find and fetch a pin:

1. `KUNAI_BLOCK_URL` is an `https` name with a public certificate and HTTP/2: `kunai-server check-block-url` exits 0.
2. `curl -I "https://<blocks>/ipfs/bafkqaaa?format=raw"` answers 200 with no redirect.
3. `removed/…`, a listing of the bucket and any other path answer 403 or 404 from outside.
4. In kunai's Kubo, `ipfs id` lists `/dns/<blocks>/tcp/443/https`, and port 4001 can be reached from outside.
5. From another network, with an unchanged Kubo 0.36 or newer that never met yours: `ipfs name resolve <pin id>`.
6. There, `ipfs routing findprovs <root CID>` names your peer ID **with** the `https` address.
7. There, `ipfs refs -r <version CID>` fetches everything; your Kubo's `ipfs bitswap stat` still says 0 blocks sent, and your CDN's log shows the requests.
8. The same after a day (records are announced again) and after an update of the pin.
9. After `kunai unpin`: the block URLs answer 404 at the CDN too, not from its cache.
10. `scripts/exit-test.sh` and `scripts/ipns-measure.sh`, still not run, for IPNS over public gateways.

## What this says about the things not started

- **Deployment, real R2, a real CDN.** Everything needed is configuration. The points above are open, and the time R2
  takes for many small objects.
- **Compression or smarter chunking.** Blocks are ciphertext, so both must happen before sealing. The chunk list has
  one exact shape per size and the server checks it: chunks of varying size need a new schema number. Weights barely compress.
- **Uploads straight to the store.** See above. `have`, resuming and the exact list of blocks per stream already fit it.
- **Publishing a key openly.** The block address serves ciphertext to anybody, so a published key opens the pin for
  everybody with no server involved, and CDN copies of removed blocks would stay readable until purged.
- **Branches, merges or tags.** Nothing here helps or hinders. Several heads mean several roots to announce.
- **Big-file upload in the browser.** The server's side is ready: streams, `have` and the declared size. The browser would have
  to read the file twice, as the CLI does, and hash it in a worker.

## What you need to do by hand

- **Your running local instance:** its data is of an older kind, which this code refuses by name. Do not
  point the new image at that volume. I left the containers `kunai-kunai-1` and `kunai-kubo-1` alone.
- **Delete the remote branch `claude/one-block-store`.** By my mistake its first commit has 3,809 build files (about
  290 MB). They hold local paths and, as far as I know, no secret. The work is on `claude/one-block-store-v2`, without them.
- **Your branch `claude/local-ui-and-setup` is not in this one,** and its decisions are numbered D193 and D194. From
  it I copied only what makes the scripts run on a Mac (`scripts/{m3-e2e,m6-e2e,m7-compose,scan-corpus}.sh`,
  `crates/kunai-cli/tests/git.rs`). Expect small conflicts there and in `scripts/bench/many-pins.cjs`.
- Set the numbers in `deploy/plans.example.toml`; they are placeholders. For large files also raise
  `KUNAI_RATE_IP_UPLOAD_BURST` and `_PER_HOUR`.

# Kunai iteration 2, session 7: the account pin

Every seed now has one account pin: an ordinary, encrypted folder pin at a
reserved number, which any device finds from the seed alone. It holds the list of
the person's pins, their favorites, links they saved, and a profile. Before
that, a path can be re-keyed, so that whoever kept its old key is locked out of what comes next.
Milestones 0 and A to E are built. Protocol 2 did not change; the passkey's keychain
is schema 3 and schema 2 is refused by name. Choices are D172 to D192 in
[DECISIONS.md](DECISIONS.md); [SPEC.md](SPEC.md) has the design under "Re-keying a path"
and "The account pin".

## How to check it

```bash
scripts/setup.sh
```

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/verify.sh all
```

`scripts/verify.sh s7` runs only this session's gate. The test that kills the
server at set points (`a_kill_at_any_step_of_a_rekey_leaves_a_pin_whole`) needs a
debug build, which is what the gate uses.

**Result:** `verify all: passed`, on commit `470c41f`, the last one with code (28 minutes,
455 checks, none skipped). An earlier run of the same code was cut off at 381 checks, none failed, when the
container restarted; this one ran from the start.

## Each requirement, and what shows it

`core` and `cli` are `cargo test -p kunai-core|kunai-cli --test account`, `repo`,
`links` and `git` the test files of that name. Browser tests are run as
`scripts/browser-test.sh tests/browser/<name>.cjs`.

| Requirement | Shown by |
| --- | --- |
| A key taken before a re-key fails after it and opens what came before | `repo`: `a_rekey_locks_out_keys_taken_before_it`; `links`: `a_rekey_ends_links_and_kept_keys_from_the_next_version_on`; `s7-rekey` |
| Siblings keep their blocks | the same three |
| A kill at each step of a re-key | `links`: `a_kill_at_any_step_of_a_rekey_leaves_a_pin_whole` |
| Links to the path end; the CLI and the app say what stays readable | `cli.rs`: `a_rekey_says_what_it_does_and_does_not`; `s7-rekey` |
| A later push does not bring the old key back | `git`: `a_push_after_a_rekey_does_not_bring_an_old_key_back` |
| The account pin is found with no lookup and no scan | `core`: `it_is_found_from_the_seed_alone_and_is_nobodys_account_key` |
| Only `profile/` can be shared, and its link reaches nothing else | `core`: `only_the_profile_can_be_shared`; `s7-account` |
| Name, bio, picture of at most 256 kB, form and display | `core`: `a_profile_has_a_name_a_bio_and_a_small_picture`; `s7-account` |
| No seed, signing key or passkey secret in it | `core`: `no_secret_is_in_it` opens every file and searches for the seed and the keys made from it |
| Keychain and account pin cannot disagree on the count | the keychain has no count; `m4-passkey`, `e2e`: `keychain_endpoints` |
| Adding or changing one pin rewrites one small file | `core`: `one_change_to_ten_thousand_pins_is_small` |
| Publish first; the list follows, is retried, never delays the pin | `cli`: `a_pin_does_not_wait_for_the_list`; `s7-account` |
| Every command and page keeps it in step | `cli`: `the_list_follows_every_command`; `git`: `a_push_of_several_commits_is_one_batch` |
| Two devices at once; a removed pin stays removed | `core`: `two_devices_writing_at_once_lose_nothing`; `cli`: `two_machines_at_once`; `s7-account` |
| A missing or broken list is rebuilt, and said so | `core`: `a_broken_index_is_rebuilt_and_a_newer_one_is_not`; `cli`: `a_missing_list_is_found_again`; `s7-account` |
| Not counted against the plan, within a cap | clients leave it out of the figure; at most 4 MiB a version, 4 versions kept. See "did not work as assumed" |
| To the server it is a pin like any other | `s7-account`, last check |
| A star is one small write; favorites load first | `s7-panel` (2.5 kB); `core`: `favorites_carry_what_a_list_shows_and_follow_the_pin` |
| A saved link is in no request but its own, and shows when it ended | `s7-panel`; `core`: `saved_links_keep_a_name_an_end_and_no_link_once_removed` |
| The list is read as it is scrolled and drawn where it is in view | `s7-panel`: 700 pins, 4 of 12 files at first, under 60 rows |
| Search sends nothing | `s7-panel` counts requests while typing |
| Both themes, phone width, other hosts, console, tokens and keys | `s5-screens`: 44 screens in each theme |

## Ten thousand pins

`scripts/many-pins.sh` publishes 10,000 real pins with one seed and measures. It fails when a
target is missed. "Spread" is after 200 old pins changed, the worse case.
All of it is [in docs/performance.md](docs/performance.md#many-pins).

| | In order | Spread | Target | |
| --- | ---: | ---: | ---: | --- |
| Sign-in to a usable panel, fetching the account pin included | 284 ms | 536 ms | 1,000 ms | met |
| Uploaded when one pin is added, browser | 28.5 kB | 27.8 kB | 100 kB | met |
| The same, CLI | 30.7 kB | 31.4 kB | 100 kB | met |
| Downloaded to open the panel | 60 kB | 205 kB | | |
| One search | 3.2 ms | 3.8 ms | | |
| Reading the whole list, once, when search is opened | 477 ms | 371 ms | | |
| Memory of the page's process, all pins read | 167 MB | 166 MB | | 121 MB without pins |
| `kunai pins` | 178 ms | 175 ms | | |

All targets are met, on localhost. Over a real network the 35 to 70 small requests of
the first panel will take longer; that was not measured.

## Screens with no artboard

Built in the style of the canvas, in both themes: `AppFavorites` and `MFavorites` (favorites,
saved links and stars in the panel and on `/pins`), `AppSaveLink` and `MSaveLink` (naming a saved
link), `AppSavedOff` (a saved link that ended), `AppProfile`, `MProfile`, `AppProfileEdit` and
`MProfileEdit`, and `AppRekey` (the question before locking out). The line shown
while a list is rebuilt has no picture; `s7-account` checks it. `AppOpen`, `AppCode`, `MPins` and the
others now have stars that the canvas does not.

## What did not work as the instructions assumed

- **"Does not count against the plan" and "looks like any other pin" pull apart.** The server cannot
  leave out what it cannot recognise. The account pin is linked to no account, so it is in no account's
  total, and the clients leave it out of what they show. The cap is kept by the
  clients; a changed client could go past it, up to what the server allows any unlinked pin.
- **Nothing stored links it to the other pins, but timing can.** A pin and then the account pin are
  written from one address within seconds. An operator who logs addresses can guess. SPEC.md says so.
- **A history grows for ever.** Removed versions leave a signed record. After 4,000 writes the
  client moves to a fresh account pin, and share links to the profile end then.
- **One change is now several writes.** The default limit for one address went from 30 to 60 a minute.
  The limit per pin did not change: after about six quick changes the list falls behind, and catches
  up with the next command or page. The CLI says so.
- **Rebuilding can show the instance every pin of a seed in one run,** as finding them always did.
- **A re-key cannot take back what was read.** Old versions stay readable with the old key.

## Tests changed, and tests not seen failing

- `m5-web` counted publishes exactly while the server said "slow down". The account pin publishes too, so it now
  accepts one or more. `git`'s count of publishes includes the list's own.
- The CLI and browser tests of the account pin, the list and the panel were seen failing before their code.
  The `core` tests in `account.rs` were not: they were written with the code, and checked by breaking
  it on purpose. `a_queue_goes_on_past_what_does_not_fit` and `no_secret_is_in_it` were
  written after the code and passed at once; the second plants a seed and checks that it is found.
- `cargo clippy -D warnings` fails on lints that were there before; it is no gate.

## Bugs found on the way

- Any error page below a saved link would have marked it as ended. Only "turned off" does now.
- The panel never finished loading in a browser without an account pin, and two readers of the list
  each fetched the same amount again. Both were in this session's code.
- A pin removed by a CLI that could not write the list stayed listed. Opening it now takes it off.
- `kunai update` of a folder dropped its title when none was given.
- The first commit of this session had a test in `git.rs` that failed in parallel runs; the next fixed it.
- The WebAssembly modules carried their function names: 2.9 MB is now 1.5 MB.

## Stubbed or incomplete

- The CLI lists favorites (`kunai pins --favorites`) and cannot star a pin, save a link or edit the profile.
- The CLI keeps no blocks: each `kunai pins` fetches the whole list, 1.3 MB at 10,000 pins.
- 500 favorites and 500 saved links at most.
- Unstarred pins and forgotten links stay as empty entries until their file is full.

## Verified only offline

- Everything ran on one machine: Chromium, server and Kubo in `--offline` mode. No public gateway or peer.
- Passkeys with Chromium's virtual authenticator. No other browser was tried.
- Phone layouts at phone width in Chromium, not on a phone.

## What this says about the things not started

- **Public profile pages.** `profile/` can be shared today by a link that never ends, and shows as a folder. A
  page needs a renderer for it, and a link that survives a new generation of the account pin.
- **Likes and follows.** Following someone is a saved link to their profile. A like that others can count
  has to be public and signed, which would tie a key to pins; the account pin must not be that key.
- **GitHub sign-in.** The seed is all that matters, and a sign-in cannot give it. It could only be a claim
  in the profile, or a place for the sealed keychain.
- **Publishing a key openly.** It cannot be taken back, but re-keying now limits it to versions so far.
- **View counting.** Saved links are not probed, so opening the panel would not count as views.
- **Branches, merges, tags in the git bridge.** The list has one row and one version count for a pin.
  Several heads need a new row field and a new schema number for its files.
- **Serving blocks from R2.** The panel reads many small immutable blocks; that is where a cache near the
  reader would help most. It would also see which blocks are fetched together.

## What you need to do by hand

- Sign in again with a key file if a passkey was set up before this session: its keychain is refused.
- If you set `KUNAI_RATE_IP_BURST` or `KUNAI_RATE_IP_PER_MIN` yourself, raise them to 60.

# Kunai iteration 2, session 6: one kind of pin, one kind of link

Every pin is encrypted with keys derived from its owner's seed, every directory
and file has a key of its own, and the only way to give a pin to someone else
is a share link its owner makes. This is protocol 2: every record has schema 2,
and data of protocol 1 is refused by name. Milestones A to D are built. Choices are D143 to
D171 in [DECISIONS.md](DECISIONS.md); [SPEC.md](SPEC.md) describes the protocol
as it stands. New screens are in [docs/screens](docs/screens).

## How to check it

```bash
scripts/setup.sh
```

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/verify.sh all
```

`scripts/verify.sh s6` runs only this session's gate.

**Result:** `verify all: passed`, on commit `edbbc08`, the last one with code (27 minutes, 407 checks,
none skipped). It was the second full run. In the first, one browser test failed: two links made in
the same second were listed in random order. That was a bug in the server; it is fixed (D171).

## The protocol as built

- **Keys.** The seed gives each pin a signing key, a root key and an owner key.
  A child's key is derived from its parent's key, its name and an epoch. So a directory's
  key opens all below it, and nothing leads up or sideways.
- **Same path, same bytes, same blocks.** Encryption is deterministic for a path in a pin.
  A renamed directory is sealed again.
- **Proof for one path.** A signed version commits to the root block, and each
  directory block carries its children's CIDs in clear, without names. Someone with one
  folder's key checks the chain of hashes from the pin ID down to their folder.
- **A share link** is `https://<instance>/s/<token>`, 256 random bits. Two
  derivations give a lookup ID and a wrapping key. The owner signs a grant: lookup ID,
  wrapped key, expiry, window. The server stores the grant and never the token.
- **Two ways to read.** A request to the link's address carries the token, and
  the server opens the pin for that one answer. `kunai get` and `git clone`
  send only the lookup ID and open it on the reader's machine.
- **Owner's notes.** The list of links, their labels and paths, and what the secret
  scan found are sealed with the owner key.

## Each requirement, and what shows it

Rust tests are in `crates/*/tests`: `links` means
`cargo test -p kunai-server --test links -- <name>`. Browser tests are run as
`scripts/browser-test.sh tests/browser/<name>.cjs`.

| Requirement | Shown by |
| --- | --- |
| No public pins, no flag anywhere | `cli`: `no_flag_makes_a_pin_public`; `e2e`: `protocol_1_records_are_refused`; `m5-web` |
| Old data is refused, never misread | `e2e`: `an_index_made_by_an_older_kunai_is_refused`, `a_backup_that_cannot_be_read_replaces_nothing`; `vectors`: `protocol_1_is_refused_with_a_clear_message` |
| No token or unwrapped key on disk, in a log, an error or a metric | `links`: `nothing_secret_is_stored_or_logged` searches the index, the block store and the log for the tokens and keys of a full run, as bytes and as text |
| Link paths are not in the access log | the same test; the log has the route's pattern only |
| No request lets the server read a pin without a grant | `git`: `the_helper_never_sends_a_token_or_a_key`; `m6-links` searches every request of the author's browser |
| Decrypted answers are not cacheable and send no referrer | `links`: `a_link_opens_a_text`; `m4-passkey` |
| No names, git IDs or titles outside sealed data | `repos`: `names_are_never_stored_in_the_clear`; `s5-folder`, `m7-repo` (requests) |
| User bytes are never active | `links`: `user_bytes_are_never_active`; `m7-repo` |
| No other host, strict policy | every browser test; `s5-shell` prints the policy |
| A subtree key opens its subtree, fails on sibling and parent | core: `a_subtree_key_opens_its_subtree_and_nothing_else` |
| Unchanged files keep their blocks | core: `unchanged_files_at_unchanged_paths_keep_their_blocks`; `repos`: `versions_cost_what_changed` |
| A subtree is checked from the signed version | core: `a_subtree_is_proved_from_the_signed_version_without_other_keys`; `m6-links` |
| The CLI and the browser build the same tree | `s5-folder`, by the git tree ID, since two pins never share blocks |
| Expired and revoked links | `links`: `expired_and_revoked_links_never_existed`, `ended_links_are_swept` |
| The first-use window | `links`: `a_window_starts_at_first_use`; `m6-links` |
| A folder's link cannot reach a sibling | `links`: `a_link_to_a_folder_reaches_only_it`; `m6-links` |
| Kill at each step of create and revoke | `links`: `a_kill_at_any_step_leaves_a_link_whole_or_absent` |
| The token never leaves the machine with `get` and `clone` | `links`: `the_token_never_leaves_the_machine` |
| The owner lists links; only the owner reads labels | `links`: `the_owner_lists_a_pins_links` |
| Limits by plan, on reads and on misses | `links`: `links_are_limited_by_plan`, `reads_and_failed_lookups_are_limited` |
| Unpinning or a removal deletes grants | `links`: `removing_a_pin_removes_its_links` |
| A pin's own address says only that it is private | `m5-web`: the same page and text for a real pin, a path in it and nonsense |
| `kunai share`, `links`, `unshare`, `get`, `verify` | `cli` |
| Clone and fetch by link, read-only | `git`: `clone_with_a_share_link_and_fetch_until_it_is_revoked`, `a_push_to_a_share_link_is_refused`; `s2-git` |
| What `publish` leaves out of a folder | `cli`: `a_folder_leaves_out_what_is_not_source`; `s5-folder` |
| One main button; no link before it is pressed | `m6-links` |
| The panel, New link, Revoke, "turned off" | `m6-links`; by keyboard alone in `s5-shell` |
| The secret warning at pin time and again at share time | `m6-links`; `cli`: `secrets_are_asked_about_when_a_link_is_made` |
| Official pins by link, badge only from the file | `scripts/official-test.sh` |
| The key shown twice in a repository's author line | `m6-links` checks the author line; `docs/screens/AppRepo.png` |
| Both themes, phone width | `s5-screens` |

## What a key per folder costs

The Go repository at one commit: 16,818 files, 161.8 MB. Medians of five; ranges and samples in
[docs/performance.md](docs/history/performance-sessions-3-to-8.md#a-key-per-folder). "Start" is the code this session began
from, measured again on the same machine just before the new code.

| Operation | git | Session 4, public | Session 4, private | Start of session 6, public | private | A key per folder | through a share link |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| First publish | 1.77 s (1.57–1.88) | 4.66 s | 4.05 s | 4.54 s (4.09–4.86) | 4.19 s (3.82–4.55) | **3.64 s** (3.41–3.77) |  |
| `kunai update`, 10 files changed |  | 0.64 s | 0.54 s | 0.80 s (0.76–0.90) | 0.62 s (0.57–0.64) | **0.73 s** (0.70–0.81) |  |
| `git push`, 10 files changed | 0.09 s (0.09–0.11) | 0.31 s | 0.33 s | 0.37 s (0.31–0.46) | 0.38 s (0.30–0.42) | **0.34 s** (0.31–0.37) |  |
| `git push`, 10 commits | 0.12 s (0.10–0.12) | 0.43 s | 0.42 s | 0.48 s (0.38–0.50) | 0.49 s (0.37–0.50) | **0.47 s** (0.35–0.48) |  |
| `git clone` | 3.04 s (2.87–3.09) | 3.97 s | 3.92 s | 4.14 s (4.13–4.44) | 4.05 s (3.65–4.09) | **3.96 s** (3.90–4.50) | 4.07 s (3.90–4.64) |
| `git fetch`, 10 files changed | 0.10 s (0.09–0.10) | 0.08 s | 0.08 s | 0.10 s (0.09–0.11) | 0.09 s (0.08–0.10) | **0.09 s** (0.08–0.10) | 0.09 s (0.08–0.10) |
| `kunai get` |  | 1.54 s | 1.67 s | 1.69 s (1.67–1.74) | 1.66 s (1.55–1.84) | **1.74 s** (1.60–1.88) | 1.70 s (1.54–1.72) |

| Stored | Session 4, public | Session 4, private | A key per folder | Against private |
| --- | ---: | ---: | ---: | ---: |
| After the first publish | 476.0 MB | 476.1 MB | **484.8 MB** | +1.8% |
| Its blocks | 18,305 | 18,305 | **18,727** | +422 |
| After all operations (two pins of the repository) | 515.7 MB | 946.8 MB | **963.8 MB** | +1.8% |

- **Time: no cost that shows, except in `kunai update`,** about 0.1 s more than a private pin
  took. It takes less than a public one did. Private pins were not scanned for secrets; now every
  pin is, as public ones were. That is the likely cause; the scan was not timed apart.
- **Bytes: 1.8% more.** The same file at two paths used to be one block in a pin. Now
  each path has its own key, so it is two. This repository has 393 such copies among its 16,818
  files; the other 29 blocks were not traced and are probably equal directories.
- **Two pins of the same content share nothing.** That was so for private pins already. For content
  that would have been public it is new: the second pin here costs as much as the first.


## Screens with no artboard

Built in the style of the canvas: `AppLandedLink` (the link after "Copy
share link"), `AppShare` and `MShare` (the New link form), `AppShareSecret` (the
warning before a link is made) and `MLinks` (the panel on a phone). The list of
links in `AppOpen` replaces the canvas's one link with "New key" and "Turn
off". `AppLocked` is now what anybody but the owner sees at a pin's own address,
and has no field for a key. `AppGone` is now seen by the owner of an unpinned pin only:
a reader's link is deleted with the pin and shows "turned off".

## What did not work as the instructions assumed

- **The path of a grant is sealed.** The instructions list "path" as a part of the grant.
  A path in clear is a file name outside sealed data, which a hard rule
  forbids. The path is in the grant, for the token's holder and the owner only.
- **Following the latest version needs a key that stays.** A link to a folder
  works for as long as that path exists. If the folder is renamed the link
  dies, and answers as if it never existed.
- **Someone who opened a link may keep the key.** Revoking stops the server.
  Whoever used `kunai get` or `git clone` holds that path's key and can open later
  versions of it if they can get the encrypted blocks, which `/api/v1/blocks` and IPFS
  give to anyone who knows a CID. The panel says so when it revokes. Re-keying
  a folder is the answer; the epochs for it are in the format, and building it was not
  small, so SPEC.md describes it.
- **"The server never stores a token" has one exception, by the operator's hand.**
  The file of official pins holds their links, as instructed. They are for everyone.
- **A failing test first, not for everything.** Milestone B's tests were written first and
  seen failing. Milestone A's code came before its tests. Milestone C's CLI tests
  were written first but not run until the code was there. In milestone D the
  main browser tests were written with the pages, not run before them.
- **The browser's older check was blind to folder uploads.** Playwright does not record a
  body sent as a Blob. No test before this one had looked inside. It now does, and
  found nothing in the clear.

## Bugs found on the way

- The access log repeated a token pasted into another route's address. It now has patterns only.
- At `RUST_LOG=debug` the HTML sanitiser logged decrypted text. Libraries stop at `info`.
- `restore --force` moved a good index away before finding the backup unreadable.
- The new checkbox and label field had no visible focus. The keyboard test caught it.
- The secret scan looked for links that no longer exist, not for share links.
- `kunai share` after a rollback told people to use `--accept-rollback`, which it did not have.
- Links made in the same second were listed in random order.
- The benchmark showed `git push` asking for each changed directory twice. Now once.

One mistake of mine: a stray command removed `tests/e2e.rs` from the working tree and
replaced `/dev/null` in this container. Both were put back; nothing was lost.

## Stubbed or incomplete

- Re-keying a folder is described, not built.
- The server refuses new pins when its disk is over 90% full. In this container that happens with
  about 25 GB still free, so keep more than that free when you repeat the tests here.
- An owner cannot see a link's address again after making it. They make another.
- On a link's page, a removed newest version is not in the list of versions until a
  newer one exists. The signature panel says that it was removed.
- The two scale tests are not part of `verify.sh all`. I ran both on the same commit and they passed:
  `scripts/git-scale-test.sh` (10,000 files: clone 7.8 s, push of one commit 0.18 s) and
  `scripts/scale-test.sh`.

## Verified only offline

- IPNS and blocks through an offline Kubo in Docker. No public gateway or peer was used.
- `scripts/exit-test.sh` was changed for the new protocol and needs a server with a public IP.
- The Compose file was run on this machine only. It has no proxy; keeping `/s/` out of a
  proxy's own log is described in docs/self-hosting.md and not tested.
- Passkeys with Chromium's virtual authenticator.

## What this says about the things not started

- **The account pin and the index (session 7).** An account pin can be an ordinary
  pin at a reserved index, sealed with the owner's keys. The index is needed: the list of
  pins is found by trying derivation indexes, and titles need a block for each pin.
- **Favorites.** A favorite of someone else's pin is a share link, so it is a token. It must
  be sealed in the account pin and must never reach the server's tables.
- **Profiles, and publishing a key openly.** An official pin is already this: a
  link with no end in a public place. A key published in a signed record would let
  anyone read without the server, at IPFS gateways too, and could never be taken back. Records
  are decoded strictly, so it needs a field of its own and, for old clients, a new schema number.
- **Counting views.** The server knows when a grant was last used, not how often, and it
  writes that at most once a minute. A count belongs in the grants table. It cannot see
  reads from IPFS or opened from blocks already fetched.
- **Running pin HTML.** It needs another origin. The page may not be told the token in its address
  or a referrer, so the frame should be handed bytes the browser has checked, not a link.
- **Caching link answers at the edge.** Everything under `/s/` is `no-store`, and an edge would
  hold decrypted text and tokens as cache keys. Blocks and grants fetched by lookup ID are
  ciphertext; blocks are cached already. That is where an edge helps.

## What you need to do by hand

- Set your proxy or CDN not to log or cache `/s/` (docs/self-hosting.md).
- Start from an empty data directory: a protocol 1 index is refused.
- Run `scripts/official-pins.sh` again: the file needs a `link` for each pin.
- Run `scripts/exit-test.sh` on a server with a public IP.

# Kunai iteration 2, session 5: the web app

The app from the canvas "Kunai app UI" is built: every artboard has a page or
state, in dark and light and at phone width. All of milestones 0 and A to F
are in. No record format, encoding rule or link format changed. Choices are
D128 to D142 in [DECISIONS.md](DECISIONS.md). The artboards are in
[docs/design](docs/design), and a picture of each built screen, under the same
name, in [docs/screens](docs/screens).

## How to check it

```bash
scripts/setup.sh
```

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/verify.sh all
```

`scripts/verify.sh s5` runs only this session's gate, `scripts/browser-test.sh`
only the browser tests.

**Result:** `scripts/verify.sh all` passed on commit `0f4c20f`, in 28 minutes on a
4-CPU cloud machine. Only this report changed after it. Tests marked
`#[ignore]` (the scale tests and one in the git suite) are not part of it, as before.

The first full run stopped in milestone 7: `pending_deletes_survive_a_restart`,
a test from session 3, looked for a list entry in the moment between the
server deleting a file and removing the entry. The server's order is right. The
test now waits for both; it passed ten times under load and in the second full run.

## What was built, and the command that shows it

Browser tests are run as `scripts/browser-test.sh tests/browser/<name>.cjs`.

| | What | Shown by |
| --- | --- | --- |
| 0 | One install command gives `kunai` and `git-remote-kunai`. README and app show the same command | `scripts/install-test.sh` |
| 0 | `/healthz` is 200 while kunai serves and takes writes; `degraded: ["kubo"]` when only Kubo is down | `cargo test -p kunai-server --test e2e -- healthz_is` |
| A | Side panel, rail, search in the browser, shortcuts, theme switch, plan usage | `s5-shell` |
| B | Text, code, data, HTML source, repository pages, versions, link panel, verification, the three error states | `m5-web`, `m6-private`, `m7-repo`, `fixes`, `m0-rollback` |
| C | New pin, just pinned, secret warning, over the limit, new version with diff, passkey, key file | `m4-passkey`, `m5-web`, `m6-private` |
| D | A folder from the browser: same root tree as the CLI, private one opened with `kunai get` and `git clone`, limits and secrets before upload, cancel, 96 MiB in 1,500 files | `s5-folder` |
| D | Memory does not follow the folder: the page grew by 62 MB for 24 MiB and 78 MB for 96 MiB (the full gate measured 61 and 81; Chromium) | `s5-memory` |
| E | Official pins: published by script, listed for visitors, badge only from the configuration | `scripts/official-test.sh` |
| F | The seven phone layouts | `s5-screens`, `s5-shell` |
| All | Every artboard's screen in both themes, with checks of text contrast, names of controls and visible focus. New pin, sign in and folder upload by keyboard alone | `s5-screens`, `s5-shell` |

Every browser test also fails on a request to another host, a link key in a
request or a referrer, a broken content policy, or an error in the console.

## Where the build differs from the canvas, and why

| Canvas | Build | Why |
| --- | --- | --- |
| `cargo install kunai-cli` | `cargo install --git … kunai-cli --locked` | The crates are not on crates.io |
| ⌘N for a new pin | Alt+N | Browsers do not give a page ⌘N or Ctrl+N |
| Views and their chart | Left out | As instructed; nothing counts views |
| "Page" beside "Source" on an HTML pin | Source only | As instructed |
| Words that a change is never lost or content cannot be removed | "Every version kept until you unpin it" | As instructed |
| "[WHO MAKES KUNAI, AND WHERE]" in About | Left out | Nobody has said what goes there |
| "[CONTACT EMAIL]" | `KUNAI_CONTACT_EMAIL`; without it About says that no address is set | As instructed |
| A tick box for `.git` | Listed, cannot be ticked | Git history is not pinned by the CLI either |
| Two greys | Slightly stronger | Under 4.5 to 1 |
| Editing a folder pin | Not offered; CLI or git | There is no multi-file editor |
| "Add files" | A small menu, Files or A folder | A browser has a separate picker for each |
| Not drawn | Text over 1 MiB offers "Pin it as a file"; an upload says when the server asked for a pause | States that come up in use |
| Link copied at once | Text: before the upload ends. Folder: when it has ended | A folder's link is not worth sending while the upload can still fail |

## What did not work as the instructions assumed

- **"The same folder gives the same root tree" holds when the same files are
  chosen.** The chooser leaves out `.env`, `.DS_Store`, dependencies and build output,
  as in the canvas. `kunai publish` leaves out only what `.gitignore` names. With
  such files in the folder the defaults differ. Tested both ways (D136).
- **Folders with symlinks or executable files** give another tree, because a
  browser does not tell the page about either. Chromium leaves symlinks out, and
  in one case seen, a link to a folder beside it, the files of the real folder
  too, without any sign to the page. Use the CLI for those.
- **The install command works for the public only after two steps of yours.**
  The repository is private, and `--git` installs the default branch,
  `claude/kunai-v1`, which does not have this work yet. The test installs from a clone of this branch.
- **Old session tests** looked for the old pages' markup. They were moved to
  the new pages; what they check is the same.

## Stubbed or incomplete

- A cancelled or broken folder upload starts over; it does not resume.
- "Turn off" is a new key that this browser does not show. There is no
  record that says a link is off (D138).
- "+a −b" is shown for single-file pins only. The version beside a file looks
  back at most 20 versions.
- `kunai update <folder>` without `--title` drops the title, as before, so the
  app then shows "Untitled folder".
- Whether the app is comfortable with a screen reader was not tried, only that names, roles, focus and contrast are right.

## Verified only offline

- Everything ran against `localhost` in headless Chromium: no TLS, no
  Cloudflare, no public IPFS gateway.
- **Only Chromium.** Not Safari, not Firefox, no real phone. Phone screens are
  Chromium at phone width.
- **Passkeys** were a virtual authenticator, not a device.
- Sign-in, clipboard and WebAuthn need HTTPS or `localhost`; a plain `http://` host name was not tried.
- That content can be fetched from other gateways is not claimed in the app.
- `scripts/official-pins.sh` ran against a local instance, not a deployed one.

## What you need to do by hand

- Merge this branch into the default branch, and make the repository public, before
  you show the install command to anyone.
- Try the app in Safari and Firefox and on a phone, with a real passkey.
- Set `KUNAI_CONTACT_EMAIL`, and publish the official pins with your key
  (docs/self-hosting.md, "Official pins").
- Say what About should say about who makes kunai.
- Decide whether `kunai publish` should also leave out `.env` and the like by default.

# Kunai iteration 2, session 4: Kubo off the request path

Publish, update, revoke, unpin and deny now answer from kunai's own store and
index and never wait for Kubo. Kubo follows through a durable queue, and
deletes removed blocks by garbage collection instead of one by one. Unpinning a
200-file repository on a node with 100 of them went from 5.2 s, and 37 s until Kubo
was done, to 0.13 s and 0.27 s. The multi-second push stalls are gone. `git push` to
a public pin is scanned for secrets, and staging no longer slows
down as a pin's upload grows.

**All numbers are loopback numbers** on one 4-CPU cloud machine with Kubo
offline. No record format, encoding rule or link format changed. Choices are D122
to D127 in [DECISIONS.md](DECISIONS.md), full numbers in
[docs/performance.md](docs/performance.md), samples in [docs/bench](docs/bench).

## What removal promises now

- **The instance:** removed content is refused as soon as the request has answered, as before.
- **The instance's IPFS node:** within the ceiling, one hour by default, as long as
  Kubo is up and answering. `kunai-server collect` does it at once, for takedowns.
- **Everyone else:** copies others have already fetched, and the provider records
  on the IPFS network, are outside kunai's control.

The same words are in SPEC.md ("Kubo follows") and docs/self-hosting.md
("Removing content").

## How to check it

```bash
scripts/setup.sh
```

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/verify.sh all
```

`scripts/verify.sh s4` runs only this session's gate.

**Final checks, on the final code:**

- `scripts/verify.sh all` passes: every gate, no failed test, 27 minutes.
- `scripts/scale-test.sh` passes: 10,000 files and 21 versions through real Kubo, first publish
  2.4 s, `kunai get` 1.1 s (session 3: 4.5 s and 1.5 s).
- `scripts/git-scale-test.sh` passes: clone 7.0 s, push of one commit 0.19 s, push of
  ten 0.52 s (session 3: 7.9 s, 0.25 s and 0.70 s).

It took four runs of `verify.sh all` to get there. None of the failures was in the product:

- Two test servers got the same port: a test let go of the port it had picked before its server took it.
- An edit of mine broke the clean-up function of `scripts/m7-compose.sh`.
- Docker Hub refused the base images (429, too many requests). They arrived on a later try.

The scale test failed once too: it counted store reads while the import before was still running. It now
waits, and counts the import with the version it belongs to. Existing tests that expected Kubo to be done when a
request answers now wait for the queue, or force a collection. One limit was raised: a small publish may
now read 14 blocks from the store instead of 12, because the import reads the two new records back. The check that
Kubo deletions survive a kill moved from `repos.rs` to `kubo_queue.rs`.

## What changed, and the command that shows it

| Part | What | Command |
| --- | --- | --- |
| 1 | With Kubo down, paused or slow every write succeeds and answers quickly, and Kubo ends up right once it is back. Tried through a proxy that drops, holds or delays calls, and with a real container stopped and paused | `scripts/kubo-away.sh`, `cargo test -p kunai-server --test kubo_queue` |
| 1 | The real server is killed with SIGKILL before and after every Kubo call of a queued operation (56 points) and started again; nothing is lost | same test, `a_kill_at_any_step` |
| 1 | `/healthz` shows the queue's depth and the age of its oldest entry | `scripts/kubo-away.sh` |
| 2 | A removal only unpins. Collections run with a minimum gap (10 min) and a ceiling (1 h), both configurable, and never while an import is half done. Publishes racing collections lose no block | `kubo_queue` tests `racing`, `ceiling`, `force` |
| 2 | `/healthz` shows the last collection and the oldest removal not collected | same |
| 3 | Measurements, below | `scripts/bench/unpin_cost.py`, `scripts/bench.sh` |
| Fix | A push to a public pin scans every new or changed file of every commit before anything is sent, and names file, line and rule. `KUNAI_ALLOW_SECRETS=1` overrides | `cargo test -p git-remote-kunai --test git -- a_secret` |
| Fix | What a staging request costs hardly depends on how much is staged (5 ms with nothing, 9 ms with 80,000 blocks) | `cargo test --release -p kunai-server --test staging` |

Each had a failing test first, except the index upgrade, whose test came after the code. An existing index is upgraded in place (schema 4), and what the old
server still owed Kubo moves into the queue.

## Numbers

**Unpin of a 200-file repository**, old and new code back to back, medians of three:

| Pinned repositories on the node | Before: answer | Kubo done | Now: answer | Now: gone from Kubo |
| ---: | ---: | ---: | ---: | ---: |
| 20 | 5.38 s | 7.50 s | 0.11 s | 0.12 s |
| 100 | 5.23 s | 37.5 s | 0.13 s | 0.27 s |

"Gone from Kubo" is with the minimum gap set to 0. By default the collection
comes up to ten minutes after the one before.

**A collection**, beside the old way:

| Node | Collection | `block/rm`, 1 block | 100 blocks |
| --- | ---: | ---: | ---: |
| 20 repositories, 4,261 blocks | 0.05–0.12 s | 0.04 s | 3.1–3.2 s |
| 100 repositories, 21,343 blocks | 0.20–0.25 s | 0.17 s | 16.1 s |

It blocks Kubo's `pin/add` and `pin/rm` for its whole length (0.16 to 0.24 s
on the larger node, 0.01 to 0.02 s when idle). `block/put`, `block/get` and `pin/ls`
go on.

**Push stalls: gone.** Forty pushes of ten commits to the medium repository,
back to back:

| Code | Median | Slowest |
| --- | ---: | ---: |
| Before | 0.55 s | 38.4 s (another took 35.5 s) |
| Now | 0.49 s | 0.63 s |
| Now, collecting as often as possible (14 collections, up to 2.0 s each) | 0.49 s | 0.70 s |

**Medium benchmark**, public pin by stream: first publish 6.79 → 4.66 s, `kunai update`
0.88 → 0.64 s, `git push` of ten files 0.37 → 0.31 s, clone 4.22 → 3.97 s. git
itself pushed 16% faster in this series, so part of that is the machine. Kubo has a first
publish of this repository 2.1 to 2.7 s after the answer.

**Staging.** The inference was right. With 80,000 blocks staged a request took 122 ms, of which 116 ms
went into adding them up; now 9 ms, against 5 ms with nothing staged. First publish of the large
repository one batch at a time: 67.3 → 20.5 s (public), 70.3 → 19.3 s (private).
About 36 s of that is this fix, and about 10 s is no longer waiting for Kubo.

## The target missed in part

| Target | Result | |
| --- | --- | --- |
| Server work per publish proportional to the change | Ten changed files in the medium repository: 0.13 s of server CPU and 0.05 s in Kubo calls. The deletion a publish leaves behind is now one `pin/rm` | **Met in full, per publish** |

One cost still grows with the node: a collection walks everything pinned. It
is not per publish. However many publishes there are, it runs at most once per ten minutes
by default, and no request waits for it.

## What turned out differently from the instructions

- **Session 3 understated the stalls.** It reported a slowest push of 7.8 s out of five. Over forty,
  the same code reached 38 s, because the deletions pile up.
- **A collection does not stop `block/put`.** So a block that is imported but not yet pinned really
  can be collected. The lock between imports and collections is needed, not a precaution.
- **A denied block inside a repository never left Kubo**, before this session too: the
  repository's own pin kept it. Now the versions that hold it are unpinned in Kubo (D125).
  kunai still serves their other files; the IPFS node no longer has those versions as a whole.
- **An online Kubo does not fail on a missing block, it searches for it.** A pin of an incomplete
  tree therefore times out. kunai then imports the whole tree again (D123).
- **The secret scan can refuse a push over an old finding.** It scans every changed file, as asked. The
  benchmark appended a line to a Go test file that has long held a test password in a URL, and the push was
  refused. The CLI has the same rule and is stricter: it scans every file, changed or not.

## Stubbed or incomplete

- `/healthz` answers 503 while Kubo is down, as before, although kunai now works without it. Do not
  let a load balancer take the instance out on that alone.
- The ceiling does not hold while Kubo is down, or while it is still busy with one very slow operation.
- Everything unpinned on the Kubo node goes in a collection. The node must be kunai's alone, with Kubo's
  own `--enable-gc` off.
- Commit messages, author lines, file names and symlink targets are not scanned for secrets, in the helper or the CLI.
- `kunai update` still reads the whole directory. `kunai get` one block at a time was not looked at.
- How long a very long queue (Kubo down for a day on a busy instance) takes to work off was not measured.
- Collections were timed up to the size of the medium repository. For larger nodes the growth is known, the time is not.

## Verified only offline

- Every number and test here: no real network, no TLS, no public gateway, no cloud object store.
- **IPNS puts** went to an offline Kubo, where they take milliseconds. That they take long on the
  public network and hold nothing up was tested only with artificial delays.
- **The behaviour of an online Kubo** on missing blocks was seen on one online node with no peers.
- That a collected block can no longer be fetched was checked on the node itself, not from another peer.
- That provider records live on for a while after removal is how IPFS works; it was not observed.
- Cloudflare purging was not exercised against Cloudflare.

## What this says about the things not started

- **Serving IPFS from kunai's own store:** no write needs Kubo any more. What remains of it is the second copy
  (231 of 516 MB for the public medium pin after all operations), 4 to 5 s of CPU for a medium first publish, and the collections. kunai's index already
  knows exactly which blocks may be served. A server reading the store directly would make removal from the IPFS
  node immediate, so no ceiling, and could refuse one denied block instead of a whole version.
- **Replacing Kubo** would still need the DHT, provider records and IPNS puts. Those are now separate from
  the rest: one kind of queue entry, plus the republish cycle.
- **Delta compression and formats:** nothing here needed a format change, and nothing learned argues for one.

## What you need to do by hand

- After upgrading, watch `kubo_queue.oldest_secs` and `kubo_gc.oldest_removal_secs` in `/healthz` on a real
  server for a day. Neither should keep growing.
- Decide whether an hour is the right ceiling for your instance (`KUNAI_KUBO_GC_CEILING_SECS`).
- Fetch an unpinned block from another IPFS node before and after a collection.
- Decide whether `/healthz` should stay at 503 when only Kubo is down.
- What sessions 1 to 3 left for a real network still applies.

# Kunai iteration 2, session 3: bulk transfer and benchmarks

Cloning, publishing and updating a real repository through kunai is now
measured beside git, before and after, on three GitHub repositories. On the
medium one (golang/go: 16,818 files, 162 MB) a clone takes 1.4 times what
`git clone --depth 1` takes, and publishing a ten-file change takes under a
second. The first publish still takes 3.7 times as long as a `git push`, and
12.4 times as long on the large repository. Removing content gets slower with
everything the node has pinned; that is the finding to act on first.

**All of these are loopback numbers**, on one 4-CPU cloud machine. Nothing was
switched off to get them: signatures, block and git ID checks and encryption
ran every time, and so did the secret scan for public pins (with
`--allow-secrets`, since the repositories hold test keys: it scans everything,
and its findings do not stop the publish). Rate and plan limits were raised by
configuration, and their cost was measured separately.

No record format, encoding rule or link format changed. Choices are D106 to
D121 in [DECISIONS.md](DECISIONS.md), full tables in
[docs/performance.md](docs/performance.md), every sample in
[docs/bench](docs/bench).

## How to check it

```bash
scripts/setup.sh
```

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/verify.sh all
```

```bash
scripts/bench.sh my-run small medium
```

`scripts/verify.sh s3` runs only this session's gate; the scale tests are
`scripts/scale-test.sh` and `scripts/git-scale-test.sh`.

**Final checks, on the final code (after the `TCP_NODELAY` and Kubo deletion
changes):**

- `scripts/verify.sh all` passes: every gate, no failed test, 18 minutes.
- `scripts/scale-test.sh` passes: 10,000 files and 21 versions through real Kubo,
  first publish 4.5 s, `kunai get` 1.5 s (session 1: 7.4 s and 5.2 s).
- `scripts/git-scale-test.sh` passes: clone 7.9 s, push of one commit 0.25 s, push of
  ten 0.70 s (session 2: 8.65 s, 0.52 s and 0.96 s).

It took four runs of `verify.sh all` to get there, and the scale test also failed
once. Each failure was traced to a test, not the product: an assumed-free pin index;
two tests that expected Kubo to be cleaned up at once, which D119 changed; and a
search for the three letters "sub" in 2 MB of ciphertext, which chance alone finds
in one run of eight. No check was removed. Details are in D106.

## Headline numbers

Medians in seconds; five runs, three for the large repository. "Before" is the
code at the start of the optimization work, one request per block. "Now" is
the final code with streams, the default.

| Repository | Operation | git | Public: before | now | Private: before | now |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Small | First publish | 0.08 | 1.05 | 0.22 | 0.21 | 0.19 |
| Small | `kunai update`, 10 files changed | 0.06 | 0.85 | 0.09 | 0.08 | 0.08 |
| Small | `git push`, 10 files changed | 0.06 | 0.11 | 0.09 | 0.11 | 0.10 |
| Small | `git clone` | 0.09 | 0.14 | 0.11 | 0.14 | 0.12 |
| Small | `git fetch`, 10 files changed | 0.05 | 0.04 | 0.04 | 0.05 | 0.05 |
| Small | `kunai get` |  | 0.19 | 0.04 | 0.16 | 0.04 |
| Medium | First publish | 1.83 | 87.6 | 6.79 | 12.7 | 5.78 |
| Medium | `kunai update`, 10 files changed | 0.11 | 74.9 | 0.88 | 0.97 | 0.56 |
| Medium | `git push`, 10 files changed | 0.11 | 1.13 | 0.37 | 1.14 | 0.42 |
| Medium | `git clone` | 3.04 | 6.47 | 4.22 | 6.89 | 3.91 |
| Medium | `git fetch`, 10 files changed | 0.10 | 0.19 | 0.09 | 0.19 | 0.09 |
| Medium | `kunai get` |  | 13.6 | 1.85 | 13.8 | 1.69 |
| Large | First publish | 2.25 | 213 | 26.9 | 85.2 | 28.0 |
| Large | `kunai update`, 10 files changed | 0.11 | 126 | 1.54 | 1.84 | 1.18 |
| Large | `git push`, 10 files changed | 0.11 | 3.11 | 0.73 | 3.64 | 0.71 |
| Large | `git clone` | 4.89 | 16.3 | 7.35 | 16.4 | 7.98 |
| Large | `git fetch`, 10 files changed | 0.12 | 0.30 | 0.13 | 0.29 | 0.14 |
| Large | `kunai get` |  | 38.8 | 4.22 | 40.6 | 5.13 |

## Targets

| Target (medium repository) | Result | |
| --- | --- | --- |
| Clone by stream within 3 times `git clone --depth 1` | 4.22 s public, 3.91 s private, against 3.04 s: 1.4 and 1.3 times | Met |
| Publish after a 10-file change under 2 s | `kunai update` 0.88 s public, 0.56 s private; `git push` 0.37 and 0.42 s | Met |
| Directory listing under 50 ms at the 95th percentile | 7.3 ms public, 20.1 ms private | Met |
| Server work per publish proportional to the change | The publish itself: yes, 0.22 s of server CPU for ten files on the medium repository, 0.26 s on the large one. The deletion it leaves behind: **no** | **Missed in part** |

The missed part: each publish replaces the pin's head record, and deleting the
old one makes Kubo walk every pinned tree on the node. This session moved
that walk out of the publish and into the background, which hides it from the
publisher but does not remove it.

Not targets, but far from git: the first publish, disk use (11 times git's
repository on the medium one), and `git push` of ten changed files (4.0 times on the medium repository).

## What works, and the command that shows it

| Milestone | What | Command |
| --- | --- | --- |
| 0 | A new pin from `git push` is private unless `KUNAI_PUBLIC=1`; the push prints the visibility and, for a private pin, how to get its share link (`kunai link`). A push works after the latest version was removed, built on the real latest version. Every 429 carries `Retry-After`, honoured by the CLI and the git helper. Each fix had a failing test first | `scripts/verify.sh s3` (first step) |
| A | The harness: nine operations, public and private, against git over HTTP, with server CPU, memory, requests and time in Kubo | `scripts/bench.sh my-run small` |
| B | `GET <version link>/car`: one version as a CAR stream, optionally only what differs from a version the client has; zstd for public pins; private pins stream ciphertext. The CLI and git helper verify each block as it arrives and fall back to single requests. Also tested from Kubo's own gateway, offline | `scripts/verify.sh s3` (second step) |
| C | `POST /api/v1/stage/car` takes many blocks in one signed request; a batch publish commits up to 100 versions with one head record and one IPNS record, all or nothing, each chaining from the current head. `git push` of several commits uses both | `scripts/verify.sh s3` (second step) |
| D | The fixes listed in docs/performance.md, and deletions that survive a killed server | `scripts/verify.sh s3` (third step), `cargo test -p kunai-core scan` |
| E | docs/performance.md | `python3 -I scripts/bench/tables.py times --labels baseline,after-bc,after-d` |

## Questions from the review

**Does the new secret scanner find everything the old one found?** The rules
did not change. The scanner now runs a rule's pattern only on lines that hold
one of that rule's fixed strings, so the one thing that could go wrong is a
match without such a string. Three checks:

- `literals_miss_nothing_generated_from_every_rule` parses every rule's own
  pattern and generates 50 to 100 matches from it. It requires that each holds a
  fixed string of its rule, and that old and new scans agree on the text and
  on altered copies of it. A pattern using syntax the generator does not know fails
  the test, so a new rule cannot slip past. Breaking one rule's string on purpose
  made it fail.
- The real old scanner, built from `b36c7b6`, and the new one gave the same 26
  findings on all 82,628 files of the three repositories. CPU time went from 193
  s to 1.8 s.
- The earlier fixture test still runs.

This is strong evidence over generated input, not a proof.

**Does `kunai update` scan only changed files?** No. It reads and hashes the
whole directory and, for a public pin, scans all of it. With ten changed files:
0.88 s for the medium repository's public pin and 0.56 s for a private one (1.54 s and 1.18 s for the large). Only changed blocks are uploaded. Scanning only changed files needs a
local cache, listed in docs/performance.md. `git push` does read only what
changed, but **it never scans for secrets**, also for a public pin. That was
so before this session and was not changed; see the decisions below.

**Does a pending head-record delete survive a restart?** Yes, after a fix.
Checking it showed a gap: a server killed between taking a block off its queue
and Kubo's answer left the block pinned in Kubo with nothing recording it. The
hand-over between the two queues is now one transaction, and both are worked off
at start. `pending_deletes_survive_a_restart` kills the real binary with
SIGKILL while deletes are pending in each queue, starts it again, and checks that the
blocks leave Kubo. Without the retry at start the test fails.

**How does the cost of an unpin grow?** In proportion to the pins on the node
times the blocks removed. Kubo walks all pins once per block:

| Pinned repositories on the node | Before: answer | Now: answer | Now: Kubo done |
| ---: | ---: | ---: | ---: |
| 20 | 5.9 s | 5.2 s | 7.0 s |
| 100 | 55.0 s | 7.1 s | 32.7 s |

An unpin on a full node could outlast the client's 60 second limit; the old
code did so with 200 pins. Now it deletes for about five seconds, answers, and
finishes in the background. kunai stops serving the version at once either
way. By extrapolation, not measured: deleting the medium repository from a
node with 1,000 pins of 200 files each would take Kubo about seven hours.

## Stubbed or incomplete

- The cost of deletion in Kubo, above. A publish that needs to pin while Kubo
  walks waits for it: one push of ten commits to the medium repository took
  7.8 s against a median of 0.62 s, while one `block/rm` ran for 8.1 s. On a node with many pins this could reach the 15 second limit and refuse a publish
  with 503. That was not tested.
- `kunai get` one block at a time, now only the fallback, may be slower than before. In the tables the large repository went from 38.8 s to 52.7 s. Run back to back, the old code took 43.4 s and the new 48.0 s for a public pin, 46.8 s and 54.0 s for a private one: 11% and 15% slower. That route makes a request per block and varied a lot between runs (a private medium pin took 11.1 s in one series and 20.1 s in the next), so this could be the machine or the code. The cause was not looked for.
- Blocks Kubo refuses to delete are retried one at a time, inside the unpin, so
  an unpin can take longer than the five seconds it aims for.
- A first publish of the large repository by single batches, now only the
  fallback, takes 69 s against 27 s by stream. A likely cause, read from the code
  and not measured, is that each request counts everything the pin has staged.
- The large repository has 65,577 files and does not fit the pro plan
  (50,000); the medium one does not fit the free plan.

## Verified only offline

- Every number and test here. No real network, no TLS, no public IPFS gateway,
  no cloud object store. Kubo ran offline in Docker, and its gateway held the
  blocks because the local instance had put them there.
- The latency of opening a repository page was measured with HTTP requests, not
  in a browser.

## Departures and choices (see DECISIONS.md)

- Rate and plan limits were raised for the benchmark (D110) and measured at
  their defaults separately.
- `after-bc` for the large repository was measured with streams only: with
  the old scanner its per-block run would repeat the baseline's.
- The baseline's "push of ten commits" was added to the harness later and
  run on the baseline code then.
- The small and medium repositories were measured again after the last code
  change, after a reboot, on what was then a slower machine (the first series had a
  medium clone at 3.7 s and a publish at 6.3 s; the reported ones are 4.2 s and
  6.8 s). The slower numbers are reported, because they are of the final code.
- A replaced head record is now deleted up to a minute after the publish
  instead of before it answers, a change to D21 (D119).
- Every push of commits made on top of a version older than a removed latest
  one gets new commit IDs, because a commit ID includes its parent (D108).
- Five tests were corrected, one at the preflight and four at the end (D106).

## What you need to do by hand

- **Repeat the benchmark on a real server and network.** Install kunai there with
  the benchmark's limits (D110, `scripts/bench/bench.py` holds them), then from
  another machine:

```bash
KUNAI_BENCH_ARGS="--instance https://your-server" scripts/bench.sh real small medium
```

- Clone a public pin through a public IPFS gateway, with no kunai server
  involved (`KUNAI_GATEWAY`).
- Open a large repository in a phone browser.
- **Decide how to delete from Kubo** (decided and done in session 4). I suggest relying on Kubo's own garbage
  collection instead of `block/rm`: publishes and unpins then never wait for a walk.
  The price is that removed bytes stay fetchable from Kubo by CID until the
  next collection, which matters for content removed on purpose.
- Decide whether `git push` to a public pin should scan for secrets (it does since session 4).
- Everything under "What you need to do by hand" for the sessions below still
  applies.

# Kunai iteration 2, session 2: the git bridge

Plain git can now clone a pin, fetch new versions and push new commits,
with every object verified. `git-remote-kunai` (a new crate and binary) is
a git remote helper for `kunai://<instance>/<pin id>`. History is built on
kunai and never imported. Work followed the session's order: milestone 0
(the plan bypass), A (clone and fetch) and B (push), one commit each. No
record format, encoding rule or link format changed. Choices and
departures are D97 to D105 in [DECISIONS.md](DECISIONS.md); the exact
mapping between kunai records and git objects is in [SPEC.md](SPEC.md),
"The git bridge".

Same environment as before: a cloud sandbox, Kubo offline in Docker, the
local-disk block store, no cloud accounts. git 2.43.

## How to check it

```bash
scripts/setup.sh
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all          # every gate so far, then s2 (this session)
scripts/verify.sh s2           # this session only
scripts/git-scale-test.sh      # session 1's 10,000-file repository through git; writes target/git-scale-report.json
```

**Preflight.** Before any code was written: `verify.sh all` passed (the
first run failed once in a load-sensitive M3 test and passed on a rerun;
see D98), `scripts/scale-test.sh` passed, and the inspection checks held:
version records carry `tree` and `meta.git`, tree entries carry a git ID,
and `kunai-core` has tested blob, tree and commit ID functions
(`git_ids_match_real_git`). The last `verify.sh all` of this session
passed after the last change.

## What works, and the command that shows it

| Milestone | What | Command |
| --- | --- | --- |
| 0 | An unclaim is refused when the pin would be over the default plan; a claim (including one that moves a pin between accounts) is refused when it would put the receiving account over its plan. The error names the plan and the limit and says what to do. The review's reproduction (publish 5 MB under an 8 MiB account, unlink, repeat) now stops at the first unlink. A claim for an unpublished pin is not counted among the account's pins. Every path that changes a pin's plan without a publish is listed in D97 | `scripts/verify.sh s2` (first step), or `cargo test -p kunai-server --test repos -- unclaim_cannot_park claims_check_the_receiving unpublished_claims plans_limits_and_downgrade` |
| A | `git clone` and `git pull` of repository pins and single-file pins (`pin.<ext>`); every block, signature, tree ID, commit ID and blob ID checked before one pack is indexed; objects byte-identical to git's own (a tree rebuilt by git from the checkout has the same ID; `git fsck --full --strict` passes); parallel block fetches, unchanged directories skipped; private pins as owner (seed) and reader (`KUNAI_LINK_KEY` or `#k=`); a fetch after a revocation fails with the old key and works with the new one; a removed version becomes a shallow boundary with equal IDs before and after; a corrupted block fails the fetch and writes nothing; clones from the instance and from Kubo's gateway have identical commit IDs | `scripts/verify.sh s2`, or `cargo test -p git-remote-kunai` (with `KUNAI_TEST_KUBO` and `KUNAI_TEST_GATEWAY` for the gateway test) |
| B | `git push` to `main`, one version per commit, author, committer, extra headers and message stored as raw bytes: a round trip keeps every commit ID, with a `gpgsig` header, non-UTC time zones, a multi-line message, an executable, a symlink, a binary file, a 3 MiB file, nested directories, a directory turned into a file and a file into a directory, a mode change and deletions. Only changed blobs and the trees above them are built and staged. Refused with the rule named and nothing published: merge commits, other branches, tags, deleting `main`, force pushes, submodules, non-NFC names, names equal ignoring case, a message over the record cap, a file over the plan. A new pin takes one parentless commit; a longer history is refused with the `kunai publish <dir>` advice. A push of twelve commits against a tight rate limit is paced; cut short, it resumes. A pin made in the browser is cloned, pushed to with the browser's own key, and shows the pushed version verified in the page; a browser version then arrives with `git pull`. A CLI update arrives with `git pull`; a CLI single-file pin takes pushes. The helper never sends a link key, a content key or the seed: every byte of its requests is recorded through a relay and searched for them | `scripts/verify.sh s2` |

## Baseline times (session 1's synthetic repository)

`scripts/git-scale-test.sh`, release build, loopback HTTP to an in-process
server on the local disk, no Kubo, 4 CPUs. The repository is session 1's
generator unchanged: 10,000 entries, about 200 MiB, a 50 MiB binary, 40
files over one chunk, 4 symlinks.

| Operation | Seconds |
| --- | --- |
| `git clone` (one version, 200 MiB) | 8.65 |
| `git push` of one commit changing 10 files | 0.52 |
| `git pull` of that version | 0.41 |
| `git push` of 10 commits of 10 files each | 0.96 |
| `git pull` of those 10 versions | 0.42 |
| `git clone` of all 12 versions | 8.32 |

For comparison, session 1's `kunai get -o` of the same repository took
5.2 s and its first publish 7.4 s (`target/scale-report.json`). The
clone writes every object whole (no deltas) into one pack and computes
every git ID; performance work is session 3.

## Stubbed or incomplete

- Out of scope, as instructed: CAR streams, batch publishing, performance
  work beyond parallel fetches, branches, merges, tags, forks, pull
  requests, SHA-256 repositories.
- A push to a pin whose latest version was removed is refused as not a
  fast-forward: `main` names the newest version that remains, and git
  does not have the removed version's commit (D105).
- A single-file pin cannot become a repository by a push, and a push to it
  cannot change its title, media type or language (D105).
- A new pin created by `git push` is not linked to an account; run
  `kunai claim` (D105). There is no git-side way to choose a fresh pin ID:
  the URL must name one the seed makes.
- The pack the helper writes has no deltas; `git gc` repacks.
- The instance sends no `Retry-After` on a 429; the helper backs off on
  its own (D104).
- Concurrent publishes of two pins of one account can both pass the
  account total (pre-existing, D97).
- `cargo fmt --check` fails across the whole workspace, as before this
  session: the project has never been formatted with rustfmt, and the new
  crate follows the existing style.

## Verified only offline

- The gateway clone was tested against Kubo offline in Docker, which holds
  every block and the IPNS record because the local instance put them
  there. A public gateway, whose IPNS answer can lag or be missing, was
  not tried.
- All times are loopback on one machine; a real instance adds latency per
  request (16 parallel block requests on fetch; sequential staging on
  push).
- The browser check ran in headless Chromium only.
- HTTPS for `kunai://` URLs is implemented but every test used loopback
  HTTP.

## Departures and choices (see DECISIONS.md)

- Capabilities `fetch`, `push` and `option`, not `import`/`export`, because
  fast-import and fast-export cannot reproduce raw commit bytes (D99).
- `kunai://` means HTTPS, except for loopback hosts; `KUNAI_GATEWAY` selects
  a gateway by environment, not URL (D100).
- `main` follows the newest stored version; history stops at the most
  recent removal (D101). A fetch writes nothing unless everything verified
  (D102).
- A version's title is the commit subject; `created` is the publish time
  (D103). `kunai-core` gained `git::parse_commit` and
  `build::prepare_publish_commit`, and a clear error for a version record
  over the cap; no format changed.
- All checks before any publish (D104).
- The committed browser WASM (`kunai_wasm_bg.wasm`) was rebuilt: the
  `kunai-core` additions are compiled into it, and the gate requires the
  committed asset to equal a rebuild. 1,825,843 to 1,826,275 bytes; the
  JavaScript glue is unchanged. The first final `verify.sh all` caught
  this; it passed after the rebuild.
- "Pushing to a pin created in the browser": the browser makes only
  single-file pins, so push accepts commits that keep the pin's one file
  (D105).
- Milestone 0's test fixture first made five identical files, which hid
  the bypass by deduplication; fixed and noted (D97). The first preflight
  run failed in a load-sensitive test (D98).

## What you need to do by hand

- Review this session; the next one starts after the review.
- Install the helper where you use git: `cargo install --path
  crates/git-remote-kunai` (git 2.36 or later).
- Try a clone through a public IPFS gateway once kunai.io publishes IPNS
  records to the network.
- Decide whether the instance should send `Retry-After` on 429s, and
  whether git-created pins should be linked to the pusher's account.
- Everything under "What you need to do by hand" for session 1 below still
  applies.

# Kunai iteration 2, session 1: repositories

A pin can now hold a whole repository: any number of files of any size,
text or binary, each version a snapshot of the tree. Built in the order the
session asked for: milestone 0 (rollback detection), A (the protocol, in
kunai-core), B (uploads and storage), C (serving, CLI, web) and D (the
scale test). Each milestone ended with passing tests and a commit. Choices
the instructions left open, and the places where they were departed from,
are D71 to D96 in [DECISIONS.md](DECISIONS.md). [SPEC.md](SPEC.md) describes
everything built: Repositories, Uploading and Storing a repository, Plans and
accounts, Serving a repository, the web client and the CLI.

Same environment as iteration 1: a cloud sandbox, Kubo offline in Docker,
the local-disk block store, no cloud accounts.

## How to check it

```bash
scripts/setup.sh                      # tools for a fresh sandbox (README.md, "Sandbox notes")
eval "$(scripts/setup.sh --env)"
scripts/verify.sh all                 # iteration 1 gates, then i2m0, i2b, i2c
scripts/scale-test.sh                 # milestone D, release build, ~1 minute; writes target/scale-report.json
```

The preflight checks passed before any code was written: `verify.sh all`,
the shared-block tests and the canonical-URL test. The last full
`verify.sh all` run passed after the last change of this session.

## What works, and the command that shows it

| Milestone | What | Command |
| --- | --- | --- |
| 0 | The CLI and the browser record the head sequences they publish, refuse a rolled-back head, and accept one only when asked (`--accept-rollback`, a confirm in the browser) | `scripts/verify.sh i2m0` |
| A | Tree blocks, chunked files, large directories in parts, private sealing with a deterministic nonce, git blob, tree and commit IDs, names (NFC, case-insensitive uniqueness), path verification, updates that rebuild only changed paths. Test vectors for every rule, reproduced by the independent Python generator, git object IDs included; the same vectors pass under wasm32 | `scripts/verify.sh 1`, `cargo test -p kunai-core --test repo` |
| B | Staged upload (`have`, `stage`, publish naming the root) signed by the pin key and bound to the origin; checks at publish that walk only new blocks; held counts that follow links (schema 3, migrated from a real schema 2 index); unpin through a GC queue that survives restarts; Kubo batches and recursive root pins; plans from a config file; accounts and claims; usage; enforcement and downgrade; operator `plan set/list/usage`; deny, reindex, backup, restore and resync with trees | `scripts/verify.sh i2b` |
| C | Paths under any version link, listings, JSON, tar bundles, content types, ranges, caching; the CLI on directories (`.git`, `.gitignore`, parallel upload of only what is missing, progress, resume, `get -o`, `history --path`, `diff`, secret scanning of every text file); the repository browser with a verified panel and private repositories opened only in the browser | `scripts/verify.sh i2c` |
| D | 10,000 files, 200 MiB, 20 more versions, unpin of a middle version, reindex, backup, restore, a private copy across a revocation; the same repository refused on the free plan | `scripts/scale-test.sh` |

The rule "every operation on a version costs in proportion to what changed"
is tested, not only argued: `versions_cost_what_changed` (repos.rs) and the
scale test count block-store reads, writes and deletes and index rows per
version and per unpin.

## Scale test (milestone D)

`scripts/scale-test.sh`, release build, against offline Kubo, on the
sandbox (4 cores, 15 GiB of memory, local disk, client and server on one
machine over loopback). The repository: 10,000 entries in four
levels of directories, 198.6 MiB: 9,994 generated files (40 of them
1.5 to 2.5 MiB, the rest 2 to 12 KiB of text), a README, one 50 MiB binary
and four symlinks. Published on the pro plan through a claimed account.

| Step | Time | Result |
| --- | --- | --- |
| Version 1 | 7.1 s | 11,263 blocks, 199.9 MiB uploaded |
| Versions 2 to 21, 10 changed files each | 0.46 s average | 35 to 40 blocks, 84 to 120 KB each (version 5: 1.1 MB, one 1 MiB chunk of the 50 MiB binary) |
| Unpin version 11 | 0.52 s | 5 blocks deleted: exactly the blocks no other version uses; every other version's blocks kept, in the store and in Kubo |
| Reindex from the block store | 1.0 s | the same held counts, row for row |
| Backup | 1.4 s | 210.5 MiB |
| Restore into a new data directory | 1.1 s | then `get -o` of version 21 from the restored server: 4.1 s, every block verified |
| Private copy | 7.4 s | round-trips byte for byte; after a revocation the next version uploads 38 blocks and opens only with the new key |
| Same repository, free plan | seconds | refused before upload (50 MiB file over 25 MiB; without it, 150 MiB over 100 MiB per version), and the server refuses to stage more than 100 MiB |

Per version (block-store counters inside the server; "asked" is CIDs
queried with `have`):

| Version | Blocks uploaded | Bytes | Asked | Store writes | Store reads | Seconds |
| --- | --- | --- | --- | --- | --- | --- |
| 2 | 35 | 86,334 | 256 | 37 | 98 | 0.39 |
| 3 | 39 | 108,670 | 296 | 41 | 110 | 0.36 |
| 4 | 36 | 118,797 | 266 | 38 | 101 | 0.39 |
| 5 | 36 | 1,142,338 | 298 | 38 | 149 | 0.63 |
| 6 | 40 | 113,183 | 307 | 42 | 113 | 0.43 |
| 7 | 37 | 96,748 | 277 | 39 | 104 | 0.43 |
| 8 | 39 | 86,966 | 297 | 41 | 110 | 0.46 |
| 9 | 36 | 119,012 | 266 | 38 | 101 | 0.46 |
| 10 | 39 | 98,657 | 297 | 41 | 110 | 0.51 |
| 11 | 35 | 91,486 | 256 | 37 | 98 | 0.41 |
| 12 | 37 | 95,772 | 269 | 39 | 103 | 0.71 |
| 13 | 37 | 95,154 | 278 | 39 | 104 | 0.43 |
| 14 | 35 | 86,415 | 258 | 37 | 98 | 0.41 |
| 15 | 37 | 114,227 | 277 | 39 | 104 | 0.47 |
| 16 | 37 | 93,091 | 278 | 39 | 104 | 0.47 |
| 17 | 37 | 108,565 | 278 | 39 | 104 | 0.40 |
| 18 | 35 | 104,168 | 257 | 37 | 98 | 0.45 |
| 19 | 38 | 118,524 | 288 | 40 | 107 | 0.45 |
| 20 | 35 | 104,022 | 258 | 37 | 98 | 0.45 |
| 21 | 37 | 84,258 | 277 | 39 | 104 | 0.41 |

Writes are always the uploaded blocks plus the version and head records.
Reads (the client reading the changed directories, the server checking the
new blocks, the Kubo batch rereading them) stay between 98 and 149 for a
repository of 10,000 files. Reading the working directory and hashing it
locally adds about 0.1 s per version.

Disk use:

| When | Block store | Index | Kubo repo |
| --- | --- | --- | --- |
| After version 1 | 199.9 MiB | 11.6 MiB | 203.9 MiB |
| After version 21 | 202.8 MiB | 11.6 MiB | 206.9 MiB |
| End (with the private copy) | 403.3 MiB | | 407.3 MiB |

Twenty versions add 2.9 MiB to the block store. The index is about 1 KiB
per block (held rows and check stats). Nothing was optimized beyond
removing work that grows with the repository.

## Browser bundle sizes

Bytes as served, then gzip -9. Before is the commit this session started
from; after is now.

| Asset | Before | After |
| --- | --- | --- |
| `kunai_wasm_bg.wasm` (every page) | 1,502,243 (278,367) | 1,825,843 (388,762) |
| `kunai_wasm.js` | 37,023 (5,386) | 44,496 (6,549) |
| `kunai.js` | 19,208 (5,825) | 22,983 (6,944) |
| `app.js` | 20,917 (6,672) | 27,869 (8,884) |
| `kunai_render_wasm_bg.wasm` (decrypting pages only) | 1,326,966 (403,484) | unchanged |
| `editor.js` (editor only) | 290,462 (94,041) | unchanged |

The core module grew by 110 KB gzipped: tree reading and checking, git IDs,
and the Unicode normalization tables that name checks need (D96). It was
not trimmed this session.

## Stubbed or incomplete

- Out of scope, as asked: git import and export, CAR streams, batch
  publishing of versions, branches, merges, forks, pull requests, a
  multi-file editor, visual design, profiles. `origin`, `parents` and
  `gitlink` are reserved in the records and refused by instances.
- Repositories are published from the CLI only. The web shows them, with
  no upload or edit; the owner's actions on a repository page are remove
  and (private) replace share link.
- The CLI's directory code uses Unix file APIs (modes, symlinks). The CLI
  no longer builds for Windows; nobody has tried it there.
- A private repository's title is sealed and not shown on its page
  ("Untitled repository"); names and files are.
- Public repository pages do not read files over 1 MiB in the browser: the
  panel checks their entry, and the download comes from the server's raw
  route unverified. `kunai get` verifies them.
- Ranges: one range per request; at most 16 MiB per answer (D90).
- A bundle or a large raw file that fails a check mid-stream can only end
  the stream with an error: the 200 status is already sent (D92).
- `reindex` leaves `files` and `bytes` of repository versions empty and
  does not rebuild check stats (D87); usage and limits are rebuilt.
- Claims and unclaims are in the CLI only; /me shows the plan and usage.
- No payment code; plans are assigned by the operator (`kunai-server plan set`).
- `scripts/browser-test.sh` with no argument runs every browser test against
  one server and trips the per-address write limit (429); verify.sh runs
  each against its own server.

## Verified only offline

- Kubo: batched `block/put`, recursive root pins, `pin/update`, removal of
  blocks freed by an unpin, `resync-kubo` with trees. Against an offline
  node only; providing to the DHT with the `pinned` strategy (D81) at
  10,000+ blocks per version has not been seen on the network.
- The block store is the local disk; R2 and S3 were not used. Timings are
  for loopback HTTP on one machine: real uploads add network latency per
  staging request (four in parallel).
- Caching of the new routes is checked by their headers; Cloudflare was
  not involved.
- The browser checks ran in headless Chromium only.
- IPNS records of repository pins were stored and served locally, never
  published to the network.

## Departures and choices (see DECISIONS.md)

- Schema 1 amended in place, test vectors regenerated (as instructed); the
  schema 0 and 1 index fixtures are retired, and migration is tested from a
  real schema 2 index (D73, D78).
- Version records gain `tree`, `origin`, `parents`; metadata gains `git`;
  each version is a git commit with a synthesized author (D72).
- Names: NFC only, case-insensitive uniqueness, `.git` refused (D74).
- Private repositories seal entries, files and chunks with a deterministic
  nonce per epoch; links stay in the clear so the instance can count
  blocks (D75).
- Per-version reference rows replaced by per-pin held counts (D78); the
  staged upload (D79); a GC queue in bounded steps (D80); Kubo pins and the
  provide strategy kept at `pinned` (D81); what the publish check reads
  (D82); plans, enforcement, accounts and claims (D83 to D85); deny and
  reindex with trees (D86, D87).
- Path URLs (D88). The server never reads a private repository, even with
  `?k=`; single-file pins keep server-side decryption (D89). Text is a
  one-block UTF-8 file: a UTF-8 file over 1 MiB is served as a binary
  attachment (D90). The `/raw` of a fixed single-file version stays
  immutable, although it is not a block-by-CID route (D91). Bundles,
  directory reading, updates by git ID, `get -o`, browser verification
  (D92 to D96).
- A gate filter in verify.sh (`migrates_an_index`) matched no test after
  D73 retired its fixtures, so it passed while running nothing. It now
  names `migrates_a_schema_2_index`.

## What you need to do by hand

- Review this session; the next one starts after the review.
- Decide the plans for kunai.io and write the plans file (docs/plans.md);
  assign plans with `kunai-server plan set <account> <plan>`.
- On a networked Kubo, watch providing with the `pinned` strategy at
  repository scale, and switch to `roots` if it falls behind (D81).
- Run `scripts/scale-test.sh` on the production hardware with R2 to get
  real timings and disk use.
- Decide whether the CLI must build for Windows.
- Everything under "What you need to do by hand" for iteration 1 below
  still applies.

# Iteration 1 (v1): build report

Built from [SPEC.md](SPEC.md), milestones 1 to 7 in the spec's order. Each
milestone was finished with a passing gate and a commit before the next
began. Choices the spec did not make, and the places where it was changed,
are in [DECISIONS.md](DECISIONS.md) (D1 to D70).

A review then found three defects that had to be fixed and seven that
should be. All ten are fixed: see "Review fixes" below. Each fix was
committed with a test that failed on the code before it (D59 to D70).

Everything was built and tested in a cloud sandbox with no IPFS network.
Kubo ran in Docker with `--offline` for every test. Nothing here has touched
the public IPFS network, a public gateway, Cloudflare, R2, or a real passkey.

## How to check all of it

```bash
KUNAI_VECTOR_PYTHON=<venv>/bin/python scripts/verify.sh all
```

This runs the gates for milestones 1 to 7, then the gate for the review
fixes (`scripts/verify.sh fixes`), in order, and stops at the first
failure. The last full run passed, after the last fix. It needs:
- Docker;
- Rust 1.97 with the `wasm32-unknown-unknown` target;
- `wasm-bindgen-cli` 0.2.130;
- Node 22 with Playwright and Chromium;
- the Python venv in `crates/kunai-core/vectors/gen_vectors.py`.

Behind a TLS-intercepting proxy, also set `KUNAI_BUILD_CA` to the proxy's CA
file for the Docker build. One milestone at a time: `scripts/verify.sh 5`.

Every new check was also run against code broken on purpose. Each failed as
it should have. The list is under "Checks of the checks" below.

## What works, and the command that shows it

| What | Command | Milestone |
| --- | --- | --- |
| Test vectors for every encoding rule, regenerated by an independent Python implementation and compared byte for byte | `scripts/verify.sh 1` | 1 |
| kunai-core builds for wasm32 and gives the same bytes, CIDs and signatures as the native build | `cargo test -p kunai-core --target wasm32-unknown-unknown --test vectors` | 1, 4 |
| kunai-core's CIDs equal Kubo's for the same bytes (raw and DAG-CBOR) | `scripts/m1-offline.sh` | 1 |
| Version, head and IPNS records signed by a user-held key verify, and Kubo resolves the IPNS record (forged records do not resolve) | `scripts/m1-offline.sh` | 1 |
| A private pin round-trips: encrypt, publish to Kubo, fetch through Kubo's gateway with no kunai server, verify, decrypt | `scripts/m1-offline.sh` | 1 |
| Revocation: the old link key fails, the new one works, content CIDs are unchanged, and a version published afterwards does not open with any earlier key | `scripts/m1-offline.sh`, `scripts/m6-e2e.sh`, `tests/browser/m6-private.cjs` | 1, 6 |
| The IPNS measurement tool reports injected faults exactly (lag, flaky, slow, corrupt, down) | `scripts/m2-check.sh` | 2 |
| Server and CLI end to end: publish, raw fetch with provenance headers, versions, history, revoke, unpin, aliases, `verify --gateway` through Kubo with no kunai server | `scripts/m3-e2e.sh` | 3 |
| Recovery: the index from the block store, the block store from Kubo, Kubo from the block store | `scripts/m3-e2e.sh` | 3 |
| Publish from the browser (signed and encrypted in WASM), then verified by the CLI; a passkey protects the key and restores it after the browser's storage is lost | `scripts/browser-test.sh tests/browser/m4-passkey.cjs` | 4 |
| Web client: editor (CodeMirror), the link shown before the upload confirms, retry on failure, sealed state, pin page, verified panel (tampering is detected), versions with diff, "your pins", Markdown and code rendering, sanitizing, strict CSP with no violations | `scripts/browser-test.sh tests/browser/m5-web.cjs` | 5 |
| Browser-only `#k=` links on every link form (latest, numbered, permanent, alias), with the key in none of the reader's requests | `scripts/browser-test.sh tests/browser/m6-private.cjs` | 6 |
| "Replace share link" from the pin page, with the limit of revocation stated in the confirmation | same | 6 |
| Secret scanning before a public publish or a new version of a public pin: browser (warn and confirm) and CLI (refuses without `--allow-secrets`); 10 of 15,686 real source files flagged | `scripts/m6-e2e.sh`, `scripts/scan-corpus.sh` | 6 |
| Hardening: writes rate-limited before parsing; IPv6 limited per /64; client address from a trusted proxy header; a `k=` on any route means `no-store`; slow clients cut off; connection cap; denylist on every path; Cloudflare purge lists (against a fake API); backup and restore | `cargo test -p kunai-server --test e2e` | 7 |
| Self-hosting with Docker Compose: Kubo's RPC and gateway unreachable from outside, only 8080 and 4001 published, non-root, restart, backup from the running stack and restore after the data volume is deleted, no key in the logs | `scripts/docker-build.sh && scripts/m7-compose.sh` | 7 |

The four rules given as non-negotiable are each covered by tests:

- **No seed or pin key reaches the server.** The M6 browser test derives
  the author's keys itself. It then checks every URL and body the author's
  browser sent during the run (publishes, new versions, a replace) for the
  seed, pin signing keys and content keys. The server's e2e test searches
  the database and data files for them. The CLI sends only signed records,
  by construction.
- **Content and link keys are never logged or stored.** The server's e2e
  tests capture all log output and search it and the database for every key
  and the seed. The Compose test searches the container logs.
- **Requests that carry a key are never cacheable.** `no-store` is applied
  on every route, including errors, redirects and routes that do not read
  keys. Tested in `keys_on_any_route_are_never_cached` and `pin_pages`.
- **Raw content is `text/plain` with `nosniff`.** Asserted in `end_to_end`
  and `pin_pages`.

## Review fixes

Fixed in the order given. After each fix, `scripts/verify.sh all` passed
before the commit. Every Rust test named here was written first, run
against the code before its fix, and seen to fail there. So were the
browser checks for Should 3 and 4. The browser check for Should 6 was
added with its fix, beside a server test that had failed first. All of them run in
`scripts/verify.sh fixes`; each line's command runs that item alone. Commands that
say "with Kubo" need `scripts/kubo-offline.sh start` and
`KUNAI_TEST_KUBO=http://127.0.0.1:5001 KUNAI_TEST_GATEWAY=http://127.0.0.1:8088`
in front of them.

| Item | Status | Tests | Command | Entry |
| --- | --- | --- | --- | --- |
| Must 1: shared content blocks | Fixed. One reference per block per version that uses it (and one per current head); a block leaves the store and Kubo only with its last live reference. The same rule in deny (`KUNAI_DENY_PURGE`), whole-pin unpin, reindex, backup and restore, and `resync-kubo`. `/api/v1/blocks/<cid>` is denied if the CID is denied or every pin that references it is. Schema 0 indexes migrate in place | `shared_public_text_survives_the_other_pins_unpin`, `copied_ciphertext_cannot_be_deleted_by_the_copier`, `repeated_text_in_one_pin_survives_unpinning_one_version`, `same_bytes_under_another_codec_stay_in_kubo`, `deny_spares_blocks_other_pins_use`, `shared_blocks_survive_backup_restore_and_resync`, `unpinned_version_leaves_kubo`, `reindex_rebuilds_the_index`, `migrates_an_index_from_schema_0` | with Kubo: `cargo test -p kunai-server --test e2e -- shared_public_text copied_ciphertext repeated_text same_bytes deny_spares shared_blocks_survive unpinned_version_leaves reindex_rebuilds migrates_an_index` | D59, D60, D61 |
| Must 2: cacheable URL variants | Fixed. Only the canonical path with no query string is publicly cacheable; every other spelling is `no-store` (chosen over redirects). Pin IDs (lower-case base36) and CIDs (lower-case base32) are parsed strictly on raw links, blocks, pin info, IPNS records, aliases and assets. Cloudflare section in `docs/self-hosting.md`, marked unverified | `only_canonical_urls_are_publicly_cacheable` | `cargo test -p kunai-server --test e2e -- only_canonical_urls` | D62 |
| Must 3: IPNS republishing | Fixed. Bounded concurrency (`KUNAI_REPUBLISH_CONCURRENCY`, 32) and a per-put timeout (120 s); the time of each pin's last successful put is stored and the stalest go first; the cycle time is recorded, a warning is logged past `KUNAI_REPUBLISH_WARN_SECS` (half the 48-hour expiry), and `/healthz` reports the cycle and the oldest unpublished record. Schema 1 indexes migrate in place | `republishing_is_bounded_concurrent_and_stalest_first` (a fake Kubo that delays, hangs and fails puts), `migrates_an_index_from_schema_1` | `cargo test -p kunai-server --test e2e -- republishing_is_bounded migrates_an_index` | D63 |
| Should 1: storage budget | Fixed. Byte budgets per client address and per pin next to the write counts; new pins refused (507 `instance_full`) past a disk high-water mark (90%) | `byte_budgets_and_disk_high_water` | `cargo test -p kunai-server --test e2e -- byte_budgets` | D64 |
| Should 2: write lock | Fixed. A lock per pin (and per block, for shared blocks) replaces the global lock; Kubo calls on the write path time out (`KUNAI_KUBO_WRITE_TIMEOUT_SECS`, 15 s); a timed-out Kubo unpin is queued and retried | `writes_to_one_pin_do_not_wait_for_another` | `cargo test -p kunai-server --test e2e -- writes_to_one_pin` | D65 |
| Should 3: rollback detection | Fixed. The browser and the CLI remember the highest head seq verified per pin and refuse a lower one, naming both; the verified panel says freshness is the instance's word | `the_cli_refuses_a_rolled_back_head`, `tests/browser/fixes.cjs` | `cargo test -p kunai-server --test e2e -- the_cli_refuses` and `scripts/browser-test.sh tests/browser/fixes.cjs` | D66 |
| Should 4: long histories | Fixed. The version list is paged on the pin page (50) and in `/api/v1/pins/<id>` (100, `before`, `limit`, `next`); the verified panel checks the shown version first and walks the chain on demand | `pin_history_is_paged`, `tests/browser/fixes.cjs` | `cargo test -p kunai-server --test e2e -- pin_history_is_paged` and the browser test | D67 |
| Should 5: revocation limit | Fixed. A pin can be revoked 744 times (each head record holds one 88-byte wrapped key per revocation, in 64 KiB). The builders (CLI and web, through WASM) refuse the next one with a clear message; the server answers 413 naming the cap and the limit. Documented in README, `kunai revoke --help` and `docs/self-hosting.md` | `revocations_stop_at_the_record_size_cap`, `an_oversized_head_record_is_refused_clearly` | `cargo test -p kunai-core --test vectors -- revocations_stop` and `cargo test -p kunai-server --test e2e -- an_oversized_head_record` | D68 |
| Should 6: removed latest version | Fixed. `/p/<pin>` answers 410 with a page that says the newest version was removed and links the newest that remains (the link keeps a private pin's key, in the browser); plain-text clients get the same pointer | `a_removed_latest_version_points_to_the_newest_remaining`, `tests/browser/fixes.cjs` | `cargo test -p kunai-server --test e2e -- a_removed_latest_version` and the browser test | D69 |
| Should 7: unpin replay | Fixed. The signed unpin command carries the instance origin; the server refuses a command signed for another origin, or a non-canonical one, and tells an older client to update. Only the command format changed: the Python reference changed with it, and only the two command vectors in `v1.json` moved | `an_unpin_signed_for_another_origin_is_refused`, `instance_origins_are_canonical` | `cargo test -p kunai-server --test e2e -- an_unpin_signed_for_another_origin` and `cargo test -p kunai-core --test vectors -- instance_origins` | D70 |

The encoding rules, record formats and link formats are unchanged, apart
from the unpin command (Should 7), which is never stored. Existing pins
still verify: the migration tests start from index fixtures written by the
milestone 7 server (`tests/fixtures/index-v0`) and by the server after Must
1 (`index-v1`), through their own CLI, and check that every pin verifies
and serves after the upgrade. `scripts/make-index-fixture.sh` rebuilds
them from those commits.

### Found while fixing, not in the review

- **`reindex` brought unpinned versions back** when their content was
  still present because another version or pin shared it. Unpins now write
  tombstones to the block store, and reindex honours them (D60).
- **Recursive Kubo pins kept every unpinned version on IPFS.** A head
  pinned recursively pins its version, that version's content and every
  earlier version. So unpinning a version removed nothing from Kubo while
  any later head existed, and `block/rm` errors were ignored. Pins are now
  direct; `resync-kubo` converts old recursive pins and removes orphans;
  block/rm errors are reported (D61).
- **Kubo keys blocks by multihash, not CID.** A raw block with the same
  bytes as a DAG-CBOR record is the same block to Kubo. Without care, a
  pin could upload a raw copy of another pin's head record and then delete
  it by unpinning. References are compared by multihash too (D61).
- **The deny rule from D55 could be turned against a victim.** Denying a
  private version also denied its ciphertext CID. Anyone who copied the
  ciphertext into their own pin, and got that pin denied, got the victim's
  content denied with it. Private ciphertext is now denied only through its
  own references; public text still is denied by CID (D59).
- **Indexes from before the fix can't recover content the bug already
  deleted.** Migration keeps what is there; those versions show as removed
  after reindex (D59).
- **Kubo unpins that fail were lost.** They are now queued and retried by
  each republish cycle and by `resync-kubo` (D65).
- **Per-pin locks alone reopen the shared-block race.** Two pins can
  release the same block at once. Each block also has a lock, taken in a
  fixed order after the pin lock (D65).
- **The CLI's `update` scans up to 4096 key indexes per call** to find a
  pin's index. That made a 130-version test take nine minutes. Not changed;
  the test builds versions directly.
- **Rollback detection protects only a client that has seen the newer
  state.** A first-time reader, or one with cleared storage, still takes
  the instance's word (D66). The panel now says so.
- **The disk high-water mark doesn't see an S3 store,** or Kubo's datastore
  on a different disk (D64).
- **Unpin commands can still be replayed at the same instance** within the
  five-minute window. That is harmless, since unpin is idempotent and the
  pin key signed the intent (D70).

## Stubbed or incomplete

- **The public-gateway exit test and the IPNS measurement have not been
  run.** Both are written: `scripts/exit-test.sh` and
  `scripts/ipns-measure.sh`. The measurement decides the spec's open
  question about the role of IPNS. Until it runs, that question is still open.
- **Visual design** has not been done, as instructed. The UI is plain HTML
  with one small stylesheet. The spec also defers design to its own pass.
- **Quiet IPNS re-signing on "your pins" is not implemented.** Records are
  valid for 100 years instead (D14), so no renewal is needed.
- **Cloudflare:** the purge calls are built and their URL lists are tested
  against a fake API (D57). Nothing has run against Cloudflare itself, and
  neither has the caching behaviour the cache headers are designed for.
- **R2:** the S3 block store (`KUNAI_BLOCKSTORE=s3`) is written with
  `object_store` but has never run. Every test used the local-disk store.
- **No global cap** on new aliases or keychains. They are limited per client
  and per pin only (D52).
- **There is no license, as instructed.** `Cargo.toml` says
  `license = "UNLICENSED"`, which is not a license. The bundled CodeMirror
  code carries its own MIT notices (`editor.js.licenses.txt`).

## Verified only offline

Each of these passed against Kubo 0.41 running `--offline` in Docker, or
against a fake. None has been seen on a real network.

- **CID parity with Kubo:** checked against an offline node. Parity does not
  depend on the network, but blocks were never fetched by another peer.
- **IPNS records are valid:** Kubo resolves them, but offline Kubo resolves
  from its local store, and its `routing/put` does not even validate records
  (D17). Real DHT publishing, resolution by other peers and the 12-hour
  republish against a real DHT have not been seen.
- **Private pin round trip and revocation:** done through Kubo's own local
  gateway, not a public one. The public version is `scripts/exit-test.sh`.
- **`kunai verify --gateway`:** run only against the local Kubo gateway.
- **Kubo announcing pinned content:** the `server` profile,
  `Provide.Strategy pinned` and the sweep provider are configured but have
  never announced anything.
- **Stopping the network from fetching denied or unpinned content:** unpin
  and `block/rm` happen in Kubo, but no outside peer tried to fetch.
- **`restore-store` reading Kubo's local copy only (`offline=true`):** Kubo
  accepted the flag, but the node was offline anyway.
- **The IPNS put after the response (D53):** tested only with offline Kubo,
  where the put is instant.
- **The measurement tool's correctness:** checked against a fake gateway,
  not a real one.
- **The Docker image build:** run only through this sandbox's proxy, with
  the CA passed as a build secret. The plain build path, without the secret,
  has not been run.

Added by the review fixes:

- **Cloudflare cache rules and purges (Must 2):** the cache rule for
  extension-less URLs, the query-ignoring cache key, and the purge check in
  `docs/self-hosting.md` were written from Cloudflare's documentation and
  never applied to a real zone. The server-side behaviour is tested; the
  rules are not.
- **Republishing at scale (Must 3):** concurrency, timeouts and ordering are
  tested against a fake Kubo RPC that delays, hangs and fails puts. Real
  DHT put times, and how many pins one worker covers in 24 hours, are
  unmeasured; `scripts/ipns-measure.sh` measures resolution, not put
  throughput.
- **Kubo write timeouts and the queued unpins (Should 2):** tested with a
  fake Kubo that hangs; offline Kubo never hangs.
- **Direct pins removing unpinned content (Must 1, D61):** shown with
  offline Kubo's `pin ls`, `block/stat` and its own gateway. No outside
  peer tried to fetch the removed blocks.
- **The disk high-water mark (Should 1):** tested with the mark set to 0%,
  so any real use is over it, not with a full disk.
- **Rollback detection in the browser (Should 3):** the older record was
  injected with Playwright's request routing, not served by a real
  rolled-back instance or cache.
- **Unpin origins (Should 7):** tested with two instances on loopback
  addresses. A deployment behind a proxy whose public URL differs from
  the address the CLI uses has not been tried. The rule is documented: the
  CLI's `--instance` must be the public URL.

## Departures from the spec

Each is explained in DECISIONS.md.

| Spec says | Built | Why | Entry |
| --- | --- | --- | --- |
| Head `keys` is a map from epoch to key | A list of `{epoch, key}` | DAG-CBOR map keys must be strings | D10 |
| Sign over the encoding with `sig` absent | The same, with a domain prefix per record kind | One key signs four kinds of message | D8 |
| AD = pin key ‖ number (content) and pin key ‖ epoch (wrapped keys) | Each also has a purpose tag; wrapped keys also carry the generation | With the AD as given, metadata could pass as content and some ADs collide | D9 |
| IPNS validity one year, re-signed quietly | 100 years, no re-signing | Only the author can re-sign; a CLI-only author's pins would go dark after a year | D14 |
| `rust-ipns` | An in-house encoder | It drags a second crypto and CBOR stack into the browser bundle | D3 |
| `sqlx` | `rusqlite` | One box, short queries, no build-time database | D18 |
| The server publishes IPNS on publish | Not awaited; it runs after the response, and failures are left to the republisher | A slow DHT put would hold the global write lock | D25, D53 |
| Revoke unpins the old head record | Every new head, from publish or revoke, unpins the previous one | Stop serving old wrapped keys in every case | D21 |
| Unpin "removes blocks" for a version | Only the content block; the signed version record stays | Keeps the chain walkable and verifiable | D22 |
| Pages cached for a short time | Negotiated URLs are `private, no-cache` | Cloudflare ignores `Vary: Accept`; private caches showed stale versions | D20, D40 |
| Browser-only links render with the same crate | The same crate without highlighting, in a second, lazily loaded WASM module | Bundle size; the spec names this fallback | D39 |
| CodeMirror 6 for the editor | CodeMirror core with no language modes, in a shadow root | Bundle size; the strict CSP blocks injected style elements | D41 |
| Secret patterns include "private key headers" | A header counts only with key material after it | In real code the header alone is mostly mentions in docs and parsers | D47 |
| Warn before a public publish | The browser warns and confirms; the CLI refuses without `--allow-secrets` | An agent running the CLI cannot answer a prompt | D47 |
| R2 is the primary block store | Local disk by default; R2 is optional and untested | Self-host default (the spec allows it); no cloud accounts here | D56 |
| Kubo RPC and gateway bound to localhost | Kubo's gateway moved to port 8081 | kunai shares Kubo's network namespace and uses 8080 | D56 |
| The unpin command: operation, pin ID, target, timestamp | Also the instance origin | Stops a command being replayed at another instance (review, Should 7) | D70 |
| "Each version's blocks" are removed on unpin | A block goes only when no other live version or pin references it | Blocks are shared by content address (review, Must 1) | D59 |

Where the spec was silent, these were designed and documented:
- encoding details (D6, D7, D11, D12, D13, D16);
- the passkey keychain endpoints (D31, D32);
- pin index allocation (D23);
- status codes (D24);
- denylist mechanics (D26, D55);
- aliases (D28);
- the seed's text format (D49);
- client addresses behind proxies (D52);
- timeouts (D54);
- backups (D58).

## What you need to do by hand

### Scripts to run on a server with a public IP

1. **The exit test** (milestone 1's real claim). Run it on a Linux server
   with Kubo 0.39+ online and port 4001 TCP/UDP open:

   ```bash
   scripts/exit-test.sh publish
   ```

   Then fetch from another machine:

   ```bash
   scripts/exit-test.sh fetch https://ipfs.io
   ```

   Repeat the fetch with `https://dweb.link` and
   `https://trustless-gateway.link`. Details are in `scripts/README.md`.
   Delete `exit-test.json` afterwards: it holds a throwaway pin's keys.

2. **The IPNS measurement**, for a week on the same kind of server.
   Optionally, add a second Kubo node on another network.

   ```bash
   scripts/ipns-measure.sh setup
   ```

   ```bash
   tmux new -s ipns 'scripts/ipns-measure.sh run'
   ```

   ```bash
   scripts/ipns-measure.sh summary
   ```

   Send back `ipns-measure/probes.csv` and the `summary` output. The result
   decides whether IPNS stays a headline feature (`scripts/README.md`, "How
   to read it").

3. **The self-host stack online:** run `docs/self-hosting.md` on that server,
   with Kubo online (no test override). Check that a pin published there
   reaches a public gateway:

   ```bash
   kunai verify <link> --gateway https://ipfs.io
   ```

### Passkey devices to test

The passkey flow ran only in headless Chromium, with Chrome DevTools'
virtual authenticator set to report PRF support. No real authenticator has
been used, and neither has Safari or Firefox. Test create, then restore on
a second device, on:
- Safari on macOS, with iCloud Keychain;
- Safari on iOS;
- Chrome on Android, with Google Password Manager;
- Chrome on Windows (Windows Hello) and on macOS;
- Firefox on desktop;
- a hardware security key that supports `hmac-secret`/PRF.

The spec's fallback, if PRF fails on a major platform, already works: the
device key plus seed export (`/me`, "Export key").

### Accounts to set up

- **Cloudflare:** a zone for the domain, and an API token with cache-purge
  permission (`KUNAI_CF_ZONE`, `KUNAI_CF_TOKEN`). Check the caching and
  purging behaviour (D20, D57) against the real API.
- **R2** (or another S3-compatible store), if you want the spec's primary
  block store: a bucket, keys, and `KUNAI_BLOCKSTORE=s3`. This path has
  never run.
- **A server** with a public IP for the three runs above.

### Decisions still open in the spec

- License.
- The role of IPNS: waits on the measurement.
- Scanning private pins: never in v1, as assumed.

## Checks of the checks

Each new check was run against code broken on purpose, to show it can fail:

- **M3:** pointing the server at the wrong Kubo URL fails the server test.
- **M5:**
  - disabling the sanitizer fails `pin_pages`;
  - a changed `editor.js` fails the asset-reproducibility check.
- **M2:** a skipped measurement round is reported.
- **M6:**
  - disabling the scan in the browser fails the browser test;
  - faking the replace-link action fails it too;
  - removing the CLI's scan on `update` fails `m6-e2e.sh`.
- **M7:** each of these breaks fails its test:
  - the `k=` no-store rule;
  - rate-limiting before parsing;
  - IPv6 /64 buckets;
  - denying a version's content;
  - the revoke denylist check;
  - the header timeout;
  - the connection cap;
  - purging the superseded head;
  - `deny` waiting for its purge;
  - Kubo's RPC on 0.0.0.0, which fails `m7-compose.sh`.

Two M7 tests passed when their fixes were reverted, so they were testing the
wrong thing. Both were rewritten until they failed:
- the revoke test reached an earlier refusal in the CLI;
- the connection-cap test counted a timeout as a refusal.

The browser tests for M4, M5 and M6 have each passed several repeated runs
in a row.

For the review fixes, besides each test failing on the code before its
fix, these were broken on purpose once the fix was in. Each break failed its test:
- **Must 1:**
  - the multihash comparison;
  - tombstones;
  - the deny rule;
  - recursive pins.
- **Must 2:**
  - the middleware's query-string rule;
  - strict parsing.
- **Must 3:**
  - unbounded concurrency;
  - no per-put timeout;
  - no stalest-first ordering.

Two problems in the tests themselves were fixed along the way:
- The concurrency check counted a put that kunai had already dropped. The
  fake Kubo now counts with a drop guard.
- The republish test raced the publish path's own IPNS put. Its server now
  runs without Kubo.

