# Kunai iteration 2, session 14: timestamps, three fixes, and an agent trial

An owner can have a version stamped into the Bitcoin chain, and anybody with a link can check by when it existed without trusting the instance. Three faults of session 13 are fixed, and a model has used kunai with no help.
Branch `claude/vibrant-hopper-l2b262`, from `claude/kunai-v1`. Choices are D362 to D371 in [DECISIONS.md](../../../DECISIONS.md); what it does is in SPEC.md under [Timestamps](../../../SPEC.md#timestamps).
**No record, schema or cryptographic construction changed.** The index has one new table (migration 14).

## What you have to know before you deploy

1. **The server speaks to other hosts now:** four public OpenTimestamps calendars, and two block explorers. It does so when an owner presses "Stamp this version" or has uploaded a proof. `KUNAI_CALENDARS=off` stops the sending. A host with a closed firewall needs the six names in [docs/self-hosting.md](../../../docs/self-hosting.md).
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
