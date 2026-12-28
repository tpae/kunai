# Kunai iteration 2, session 13: following a link, and tools for agents

An agent that is handed a share link can now read it, ask cheaply whether it changed, wait for the next version, and learn all of that from the instance.
An agent that writes has `kunai wait` and `kunai mcp` in the one binary. Branch `claude/vibrant-hopper-44smdd`, from `claude/kunai-v1`.
Choices are D354 to D361 in [DECISIONS.md](../../../DECISIONS.md); what it does is in SPEC.md under [Following a link](../../../SPEC.md#following-a-link).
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
| **E** Tools | `kunai mcp` with nine tools; [docs/agents.md](../../../docs/agents.md) for Claude Code and Codex; a skill file (55 lines), also at `/agents/skill.md`; an `AGENTS.md` |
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
