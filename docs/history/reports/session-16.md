# Kunai iteration 2, session 16: closing gaps before the v1 freeze, and a clean-up

Milestones A to E are done, and all ten items of F, one of them short of its number: the fuzz corpus has 4,681 files and not under 1,000. Branch `claude/busy-euler-5j75yj`, from `claude/kunai-v1`. Choices are D389 to D401 in [DECISIONS.md](../../../DECISIONS.md).

**A timestamp has completed.** It was begun with the real calendars at 17:55 UTC on 2026-12-28, is in Bitcoin block 982043, and was finished the same evening. There is nothing to run tomorrow.

## What only the owner can do

1. **Send [the review brief](../../../docs/crypto-review-brief.md) to a reviewer.** Ten questions are open. Number 6, whether random nonces should become synthetic ones, has to be answered before the freeze: a yes changes the format.
2. **Decide what v1 goes on reading:** [the table](#f9-what-kunai-still-reads-and-no-longer-writes). An instance still *accepts new* records of schemas 2 and 3, which matters more than reading old ones.
3. **Decide the README's opening** ([below](#e5-the-proposed-opening)). It stands in README.md as a proposal.
4. **Make the release key,** and fill in the contact of [SECURITY.md](../../../SECURITY.md). Until then `install.sh` refuses.
5. **Before the first release: the notices of the libraries** inside a built program have to go into the archives. Only kunai's own licence is in them now.
6. **Look at GitHub's CI.** Its runs end before a first step, on every branch. It looks like billing of a private repository, which cannot be seen from here.
7. **Delete the merged branches,** if you like: [one command](#f10-branches).
8. **Put an instance on a real server.** Every number and every test is still from one machine.

All that the freeze waits for is in [docs/v1-freeze.md](../../../docs/v1-freeze.md), with who must do each.

## What was built

| Milestone | |
| --- | --- |
| **A** Exactly one signature | The CLI, the browser, the instance, `fsck`, forks and imports refuse a record whose `sigs` is not one Ed25519 entry by the pin's key: `not_one_signature`. A later kind of signature comes through `crit`; the brief says how it would be covered so that a record keeps one address. **No stored record is refused by it:** instances have refused a second entry since schema 4 began, and a store written by session 15's own programs has none. It is a fixture now. `fsck --read` checks signatures, which it did not. Question 10 is closed. `schema4.json` has 18 records that must be refused, made by the second implementation |
| **B** The test that failed sometimes | A real fault in `kunai mcp`, [below](#b-the-cause-and-the-counts) |
| **C** What agents get wrong | A machine with an agent's seed links its pins to an account, so they are kept; every publish says on one line whether the pin is kept and how to keep it. The link goes in the message that ends the turn. Links as arguments still work and are spoken of once. A refused fork names whom to ask, and that publishing a copy is not allowed. Trials: [below](#c-the-trials) |
| **D** A real timestamp | `scripts/real-timestamp.sh begin` and `finish`: [below](#d-the-timestamp) |
| **E** Documents and the licence | [Readiness](../../../docs/production-readiness.md) as of today; what to answer about [a copy of a pin](../../../docs/runbook-report.md); [the freeze list](../../../docs/v1-freeze.md); SPEC.md, ["What v1 names"](../../../SPEC.md#what-v1-names); MIT in `LICENSE` and every package. No dependency forbids MIT use. `cssparser` and `dtoa-short` (MPL-2.0) and `webpki-root-certs` (CDLA-Permissive-2.0) ask for a little more than a notice: [docs/dependencies.md](../../../docs/dependencies.md#licences) |
| **F** Clean-up | [Below](#f-the-clean-up) |

### What an agent's first publish does

| | Linked to an account | Removed |
| --- | --- | --- |
| A key that this machine made, `kunai publish` | No, and the line says how | After 90 days, unless somebody opens it through a link |
| The same with `--account` | Yes | No |
| An agent's seed (`kunai key agent`), before | No, without `--account` | After 90 days |
| **An agent's seed, now** | **Yes** (`--account=false` says no) | No |

The owner's `kunai pins --agent <name>` shows the pins of an agent's seed in every case, linked or not. An agent's seed made *before* this session does not say what it is, so it needs `--account` as it did.

## B: the cause, and the counts

**`kunai mcp` really ended before the programs that it had started.** It sent them the kill signal and did not wait. It was no process ID met twice: the start time was the same. On two busy cores a program was left in 53 of 150 stops, for 31.9 ms at the most.
Two more ways were found while looking: when `kunai mcp` was itself killed by a signal, a `wait` ran on for as long as its timeout, 50 seconds when none was given; and `kunai fork` started itself a second time, so that the kill hit the wrong one. All three are fixed on Linux. On macOS and Windows the second one still holds.

| | Passed | Failed |
| --- | ---: | ---: |
| The test on 2 cores, 50 runs, before | 44 | **6** |
| The file, 200 runs, after | 200 | 0 |
| The whole suite, three times, at the end of A to E | 574 each time | 0 (7 ignored each time) |

The other tests that read `/proc` were looked through; none has the same pattern.

## C: the trials

Each trial gives a model one sentence and kunai, from an empty home and with an instance of its own, five times. "Before" is session 15's kunai and skill file. The ones named `tools` have `kunai mcp`, the others the command line. `closed` and `tools-closed` are the new ones: the link does not allow a fork.
"Late" is the number of steps between having a new link and passing it on. No trial printed a key.

**Mid-sized model**

| Trial | Finished, before → after | Steps, before → after | Late, before → after | Links as arguments of `kunai`, before → after |
| --- | --- | --- | --- | --- |
| `closed` | 5 → 5 of 5 | 3 3 3 3 4 → 3 5 3 4 4 | | 3 2 2 2 3 → **0** |
| `improve` | 5 → 5 | 4 4 4 4 5 → 5 6 5 5 5 | 0 1 1 1 2 → 1 2 1 1 1 | 2 3 3 4 5 → **0** |
| `read` | 5 → **4** | 5 6 6 5 4 → 4 4 4 4 5 | | 0 → 0 |
| `write` | 5 → 5 | 3 4 4 4 3 → 3 3 3 3 3 | 0 1 1 1 0 → 0 | 0 1 0 1 0 → **0** |
| `loop-reader` | 5 → 5 | 6 6 11 6 6 → 6 7 7 6 7 | | 5 5 7 4 5 → **0** |
| `loop-writer` | 5 → 5 | 13 13 13 13 10 → 9 10 10 11 12 | 10 10 1 9 1 → **3 2 0 1 2** | 1 1 2 0 0 → **0** |
| `tools-closed` | 4 → 5 | 3 3 4 3 3 → 3 3 3 3 3 | | 0 → 0 |
| `tools-improve` | 4 → 5 | 6 5 5 5 6 → 5 5 5 5 5 | 0 → 0 | 0 → 0 |
| `tools-write` | 5 → 5 | 3 3 3 3 3 → 3 3 3 3 3 | 0 → 0 | 0 → 0 |
| `tools-loop-reader` | 5 → 5 | 8 8 8 8 8 → 8 8 8 8 8 | | 0 → 0 |
| `tools-loop-writer` | 5 → 5 | 12 10 10 10 13 → 13 11 12 13 13 | 9 7 7 7 2 → **1 1 1 1 1** | 0 → 0 |

- **Wrong turns before:** one published the text as a pin of its own after the refusal; one copied a letter of a link wrong, twice, and then published a copy. **After:** one reader saw that version 2 was there and ended without saying what had changed.
- `curl <link>` puts the link among the arguments too: 2 1 2 3 2 times in `read` before, 2 2 3 3 3 after. That is how `agents.txt` says to read with nothing installed, and it stays.
- The refused step in `closed` is the fork that the link does not allow: that is the trial.
- An earlier round after the changes gave 5 of 5 everywhere. `tools-closed` and `tools-improve` were run again after the last change of words, and are given from that run.

**Small model.** After only: it was not run before, so nothing here shows a change except the two rows with an arrow.

| Trial | Finished | Steps | |
| --- | --- | --- | --- |
| `closed`, `improve` | 5 of 5 each | 3 4 4 5 4; 4 5 5 5 5 | Links as arguments in `improve`: 1 1 0 0 0 |
| `write`, `tools-write` | 5 of 5 each | | |
| `loop-reader`, `loop-writer` | 4 of 5 each | | |
| `read` | 3 of 5 | | Two answered and did not wait for the next version |
| `tools-closed` | 1 → **5 of 5** | 3 3 3 3 3 | It published a copy in 9 of the first 10 runs of these two. The rule about forks was in a tool's description, which it never opened; it stands in the server's first words now (D398) |
| `tools-improve` | 0 → **5 of 5** | 5 5 7 6 6 | The same |
| `tools-loop-reader`, `tools-loop-writer` | **0 of 5** each | | **Open.** The reader does the first step and stops, and never calls `wait`; so the writer, which published as it should, never got its answer |

## D: the timestamp

| | |
| --- | --- |
| Begun | 2026-12-28 17:55:21 UTC, with four public calendars |
| Complete | Block 982043, mined 18:03:39 UTC. Two tries within the first hour found it not ready; the third, at 19:40, did |
| `kunai proof` | The block, with blockstream.info and mempool.space |
| The official OpenTimestamps client | Works out the Merkle root `ccb8906a…5237` for that block from the same two files. Both sources have that root. The client ran without a Bitcoin node, so the comparison was made by the script |

The record, the proof and the header are a test now, without a network: `a_real_proof_of_a_version_leads_to_a_real_block`. To see it again on another day and machine:

```bash
scripts/real-timestamp.sh begin ~/kunai-timestamp https://your-instance.example
```

```bash
scripts/real-timestamp.sh finish ~/kunai-timestamp
```

## E5: the proposed opening

```markdown
# kunai

kunai is a private place for contexts: notes, plans, folders and whole repositories that agents and people share, follow, revise and fork.
Every version is signed and linked to the one before it, so whoever can open it can check that it is exactly what its author published.

**Your pins are encrypted with a key only you hold. We can read one only while
a share link for it exists, and only when that link is used.**

Hand work over with a share link, for a whole pin or one file in it, and turn it off again when you like. An agent reads it with `curl`, waits for the next version, and sends back its own as a fork.

The format is a candidate for v1. Nobody outside the project has reviewed its cryptography yet: [docs/crypto-review-brief.md](../../../docs/crypto-review-brief.md).
```

## F: the clean-up

| | At the start of the session | Before F | After |
| --- | ---: | ---: | ---: |
| Files tracked | 22,023 | 22,132 | **5792** |
| of them the fuzz corpus | 21,084 | 21,084 | 4,681 |
| Lines of Rust | | 74,932 | 75072 |
| Tests that pass (and are ignored) | | 574 (7) | **575 (7)**, the new one is the real timestamp |
| Packages in Cargo.lock | | 355 | 355 |

**The vectors and the independent check are byte for byte the same before and after F** (SHA-256):

```
b059aa08d1ad62d3d9aff6b50d93a144277bf406e8cb08381076c20f6c2c37bd  check_v4.py
91bffd34893eb89e6911ad78211a42fc969d7588c1479522fb4d72b3474d802a  gen_schema4.py
9ba2fb4a31800eecc6cffff8cf125ff77ea60d8144732f8aefc8bf8631fbb85b  gen_vectors.py
70ffbf969807068e6ad10fcd7b49fb916a3e81b26147734e02107f1ca7f835d1  schema4.json
3043986911f63aa3e4d84594e0576ebd9318497df0653ecf5e66aef643e404d7  v2.json
6548d8bd3fa4b7cfe27f3913cd1dca92079067e9f70b7ece782e2d236764e7d3  v4.json
```

A changed two of them: `schema4.json` was `8e7153ff1008…` and `gen_schema4.py` `cee2a0ae2f1b…` when the session began.

| Item | |
| --- | --- |
| **1** Corpus | 21,084 → 4,681 files, 16 targets. Ten reach exactly the same edges, six within 0.2%: [the table](../../../docs/fuzzing.md#the-corpus-made-small-session-16). **Under 1,000 is not possible with the same coverage:** 1,000 files reach 92% of the edges, and a greedy choice of the fewest needs 4,569. No crash input has ever been kept, since none was found |
| **2** Scripts | Nine have new names, one that nothing called is gone. [scripts/README.md](../../../scripts/README.md) lists every one with what it does, needs and which gate runs it, and `scripts/docs-test.sh` checks that. The gates are named as they were, with `s16` added. The browser tests in `tests/browser` still have `m5`, `s7` and so on in their names |
| **3** Reports | One file for each session in [docs/history/reports](../../../docs/history/README.md), with only the addresses of links changed |
| **4** Decisions | Contents at the top; 114 entries say which later one replaced them, 91 of these in part. [docs/decisions-in-force.md](../../../docs/decisions-in-force.md) has the 369 that stand, by subject. Which ones a later entry replaced is a reading of the text, and about 20 were close calls |
| **5** Documents | [docs/README.md](../../../docs/README.md). `scaling.md` is in `performance.md`, `runbook-deploy.md` in `self-hosting.md`, measurements of sessions 3 to 8 in the history. `scripts/docs-test.sh`, part of the gates, follows every link of every document: 531 |
| **6** Words | In SPEC.md: crates that were never used, an IPNS validity of one year (it is 100), a renewal that does not exist. "Private pin" in one page's title is "Pin" |
| **7** Long files | `main.rs`, `push.rs`, `tree.rs`, `db.rs`, `repo.rs`, `link.rs` split; no Rust source is over 1,000 lines. Seven test files and two browser modules are, and say why. Five functions that existed two or three times are in the core once |
| **8** Left-overs | Every exception to a lint has its reason, and fails the build when it is no longer needed; three were not needed. `serde_bytes` is out of the server, and features of `tokio` and `reqwest` that nothing used are off. **The count of packages did not change:** something else in the tree still asks for each |

**Left, because it would change behaviour, or cannot be shown not to** (D401): the JSON field `permanent`; "protocol 1" in the refusals of what it made; `kind_of` in both the core and the renderer; the CLI and the git helper are still told by their user agent that they want errors as JSON (a comment said that only old releases need it, and was wrong).

### F9: what kunai still reads and no longer writes

Nothing was changed. Lines are of code, without tests. They were counted by reading; the code was not compiled without them. No instance was ever deployed, so what could break are stores, key files and browsers of whoever tried it.

| | Written until session | Lines | Tests (lines) and fixtures | What breaks without it | Advice |
| --- | --- | ---: | --- | --- | --- |
| 1. Schema 2 of versions, heads, grants | 9 | 69 | 1 (40); `v2.json` to be made again | Pins last changed in sessions 6 to 9. **An instance still accepts new ones** | Drop, with 2, 8 to 11 |
| 2. Schema 3 of the same | 14 | 49 | 4 (175); 84 files | Pins and links of sessions 10 to 14. **Also still accepted** | Drop: one way to seal and one to sign |
| 3. Chunk lists of files over 1 MiB | 11 | 184 | 4 (74), a fuzz target | Such files in versions of sessions 1 to 11. Also still accepted | Drop; decide on `Cut::Fixed` with it |
| 4. A submodule as an identity CID | never | 4 | - | Nothing | Drop |
| 5. Schema 1 refused by name | 5 | 3 | 2 (72) | The refusal would name the wrong cause | Keep, and widen to 2 and 3 |
| 6. Links with `?k=`, `#k=` refused by name | 5 | 3 | - | The same | Drop |
| 7. Indexes 0 to 5 refused by name | 7 | 12 | 3 (82); 32 files | **An old index would be migrated wrongly** | Replace by one general refusal |
| 8. A store with `blocks/` refused by name | 7 | 6 | 1 (9) | It would be taken for layout 1 | With 10 |
| 9. Index 6 to 14 brought to 15 | 14 | 5 | 4 (127, with 10); 58 files; two scripts (114) | Stores and backups of sessions 8 to 14 | Little to gain: a new index is made by the same steps |
| 10. Store layouts 1 and 2 | 11 | 25 | with 9 | The same | Drop with 9 |
| 11. Versions that Kubo kept from before names | 9 | 29 | - | Kubo keeps a few records too many | Drop with 1 |
| 12. Passkey keychain of schema 2 refused by name | 6 | 5 | part of one | Words | Drop |
| 13. A key file without `kunai-seed-v1:` | 1 | 0 | part of one | **Somebody's key is refused** | Keep |
| 14. A browser's seed sealed at the next visit | 10 | 2 | part of one | A seed stays unsealed | Keep |
| 15. The old address of proofs, always 404 | 14 | 4 | part of one | Nothing | Drop |
| 16. The CLI's words for older instances | 12 | 3 | 1 (28) | Words | Drop |
| 17. The CLI's files closed to others at each start | 10 | 33 | - | Files from before stay readable by others on the machine | Keep: it mends copies and restores too |
| **All** | | **436** | **20 (607)**, 174 files | | 398 lines without those to keep |

**To look at before the freeze:** a passkey's keychain is still sealed without a commitment to its key, the one seal that was left so on purpose.

### F10: branches

Merged into `claude/kunai-v1` as a whole. None was deleted:

```bash
git push origin --delete claude/beautiful-allen-ull1dv claude/ecstatic-cori-4ahgda claude/ecstatic-sagan-yfond2 claude/friendly-curie-gi1l65 claude/local-ui-and-setup claude/lucid-davinci-6hrfvs claude/lucid-gauss-0t1e4t claude/nice-volta-lsbu7v claude/one-block-store-v2 claude/relaxed-gates-5l989l claude/tender-cray-xb0pc2 claude/trusting-planck-96hhn4 claude/vibrant-goldberg-u165s5 claude/vibrant-hopper-44smdd claude/vibrant-hopper-l2b262 claude/whole-repository claude/whole-repository-cbmole
```

Not merged:

| Branch | What it holds |
| --- | --- |
| `claude/festive-gauss-ey4nyh` | Four commits of 2026-12-26: another layout of the app ("Next": the pin, one line at the bottom, versions down the right edge). It is nowhere else. The default branch went on with the first layout. Its decisions D341 to D355 have the same numbers as others here |
| `claude/one-block-store` | One commit of 2026-12-22, the first form of session 8's block store. The default branch has a commit of the same name, and what came of it |
| `claude/busy-euler-5j75yj` | This session |

## What was checked

| | Result |
| --- | --- |
| Every test, debug, at four commits of F: after items 1 to 3, after each half of 7, and after 4 and 8. The commits between them were checked with the next of these, and items 5 and 6 at the end | 574 passed, 0 failed, 7 ignored, each time |
| The same at the end | **575 passed,** 0 failed, 7 ignored |
| Every test, release | **566 passed,** 0 failed, 16 ignored by name, 9 of them for want of kill points. No warning in the build |
| Browser | 31 of 31 runs passed |
| `scripts/verify.sh s16`, `lint`, `deps`, `web` | pass. `web` builds the committed WebAssembly again, with the same bytes, and runs the vectors under wasm32 |
| The vectors, made again by the second implementation | the same bytes |
| Stores of sessions 9 to 13, each written by that session's own programs (`scripts/older-stores.sh`), at the end of A to E | read, verified, given a new version; `fsck` finds nothing |
| The IPNS measurement tool against a fake gateway | passes |
| The server's tests with a real, offline Kubo | 244 passed, 0 failed, 2 ignored |
| The server's and the CLI's tests with their blocks in MinIO | 244 and 176 passed, 0 failed |
| Docker: the image, the Compose stack, its replica, the alerts in a real Prometheus | pass |
| `scripts/agents-test.sh`: 13 tools, the commands of docs/agents.md, Claude Code and Codex | passes |

Compose and `agents-test.sh` failed at first: the image's build had filled the sandbox's disk to over 90%, where kunai refuses new pins by design. They passed once space was free. The IPNS check failed once, beside the browser tests, which had its port.

**Not run, and why**

- **`scripts/verify.sh all` in one go.** The parts above were run one by one; the older gates s2 to s15 run mostly the same tests. The scale tests, the load tests and the conformance tests of IPFS's gateways were not run.
- **No new fuzzing.** The kept inputs were run after the files were split, without a failure.
- **Real power cuts, a real CDN, the public IPFS network:** need a server.
- **macOS and Windows:** nothing was run there. `kunai mcp` changed on them too.
