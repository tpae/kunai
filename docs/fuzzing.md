# Fuzzing

Every parser of data that can come from a stranger has a target in `fuzz/`:

| Target | What it reads |
| --- | --- |
| `records` | Every request body and signed record, as bytes from the network |
| `signed` | A version record its owner signed, of schema 3 or 4, whatever is in it, with its sealed metadata |
| `heads` | A signed head record, its IPNS record and state |
| `names` | The sealed list of branches and tags in a head record; tag objects; ref names |
| `tree` | Directories whose sealed entries, links and nesting are the input |
| `chunk_lists` | Chunk lists that name each other, read as a file and by range |
| `pieces` | Compressed blocks, and piece lists whose sealed sizes and links are the input |
| `grants` | A grant, and what its token opens |
| `keychain` | The passkey's sealed keychain and its requests; the account's own files |
| `car` | A CAR stream in pieces |
| `git` | Commit and tree objects, names and paths of a repository |
| `links` | Addresses, share-link paths, tokens, IDs, ranges, remote URLs |
| `ipns` | IPNS records |
| `proofs` | An OpenTimestamps proof, one sealed as a block of its pin, a calendar's answer, a block header, and the request that uploads a proof |
| `render` | A file's name and text, as the server draws it |
| `http` | Whole requests to every route, on a server with a pin and a link |

Kunai reads no git packs: it writes them, and `git index-pack` and `git cat-file` read
them. What it parses are the objects that `cat-file` prints, which `git` covers.

What a stranger can sign or seal, the target signs or seals itself, so the fuzzer gets
behind the signature. A target fails on a panic, an arithmetic overflow, a read outside
memory, a hang of 10 seconds, 2.5 GiB of memory, or a status of 500.

```bash
rustup toolchain install nightly --profile minimal && cargo install cargo-fuzz --locked
scripts/fuzz.sh            # ten minutes for each target
scripts/fuzz.sh 60 tree    # one target, one minute
```

`fuzz/corpus` is a small set of inputs that reaches every edge of the code reached so far.
An ordinary test on the stable compiler runs all of it (`cargo test
--no-default-features` in `fuzz/`), as does CI on every push, before a short run of each
target. An input that ever failed is kept in `fuzz/regressions/<target>` and runs with
them. After a long run, `scripts/fuzz.sh --minimize` makes the corpus small again.

## The corpus made small, session 16

Until session 16 an input was also kept for passing a known edge more often. Now it is kept
for an edge that no other input reaches: 4,681 files and not 21,084. Edges with
AddressSanitizer, before and after:

| Target | Files | Now | Edges | Now |
| --- | ---: | ---: | ---: | ---: |
| `records` | 815 | 324 | 6,015 | 6,015 |
| `signed` | 657 | 309 | 7,075 | 7,075 |
| `heads` | 454 | 203 | 4,205 | 4,205 |
| `names` | 512 | 154 | 5,190 | 5,188 |
| `tree` | 434 | 133 | 3,872 | 3,869 |
| `chunk_lists` | 238 | 78 | 2,143 | 2,139 |
| `pieces` | 173 | 39 | 2,256 | 2,253 |
| `grants` | 508 | 179 | 5,257 | 5,257 |
| `keychain` | 1,203 | 414 | 5,927 | 5,927 |
| `car` | 341 | 119 | 1,450 | 1,450 |
| `git` | 726 | 138 | 1,404 | 1,404 |
| `links` | 1,136 | 302 | 3,897 | 3,897 |
| `ipns` | 224 | 71 | 1,670 | 1,670 |
| `proofs` | 477 | 140 | 2,801 | 2,801 |
| `render` | 10,453 | 947 | 15,469 | 15,444 |
| `http` | 2,710 | 1,131 | 34,355 | 34,343 |

The last few edges of six targets depend on what the process did before, such as when a table grows, and differ between two runs of one corpus by up to seven.
A thousand files would reach 92% of the edges, two thousand 96%.

## What was run

Session 15 changed what a record, a head, a grant and the account's list may hold, and ran every target whose parser changed for ten minutes with AddressSanitizer, three side by side on four cores that also built and ran tests.
**No crash, no hang, nothing over the memory limit.** The targets sign and seal under schema 4 and under schema 3 now, and the inputs of schema 3 were kept.

| Target | Minutes | Inputs run | Edges at the start | Edges reached | Peak memory, MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| `records` | 10 | 748,060 | 5,605 | 6,017 | 400 |
| `signed` | 10 | 1,395,643 | 6,186 | 7,077 | 388 |
| `heads` | 10 | 1,405,264 | 3,725 | 4,207 | 526 |
| `names` | 10 | 251,115 | 5,002 | 5,192 | 227 |
| `grants` | 10 | 218,936 | 4,625 | 5,257 | 284 |
| `proofs` | 10 | 783,435 | 2,717 | 2,801 | 510 |
| `keychain` | 10 | 1,618,038 | 5,728 | 5,927 | 306 |
| `http` | 10 | 420,285 | 33,971 | 34,430 | 509 |

All of them were still reaching new code when the time was up. The other eight targets read nothing that this session changed, and were not run.

Session 14 added `proofs`, and ran it for one minute with AddressSanitizer: 879,961 inputs, 1,821 edges, 499 MiB at the most, **no crash and no hang**.
That is a short run. Its corpus begins with the real proofs of `crates/kunai-core/tests/fixtures/ots`. The other targets were not run again.

Session 12 let `http` and `render`, the two that were still reaching new code, run until half an hour would pass with nothing new, or for three hours, with AddressSanitizer.
**Both ran the full three hours: no crash, no hang, nothing over the memory limit.** Neither came to half an hour without a new edge; they got slower, and did not stop.

| Target | Minutes | Inputs run | Edges at the start | Edges reached | Peak memory, MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| `http` | 180 | 10,936,914 | 30,396 | 31,345 | 524 |
| `render` | 180 | 4,573,360 | 14,058 | 15,490 | 608 |

They ran on the code of the session's start. What the session added to the server's paths (`POST /api/v1/blocks`) and to the formats (layout 4)
was run for 30 seconds a target, as part of `scripts/verify.sh`, with new inputs made by hand.

Session 11, on the formats of session 10, with AddressSanitizer, two to four targets side by side on four shared cores: an hour each for `http`, `render` and `names`, 16 minutes for each of the others.
**No crash, no hang, nothing over the memory limit, and so nothing to fix.**

| Target | Minutes | Inputs run | Edges reached | Peak memory, MiB |
| --- | ---: | ---: | ---: | ---: |
| `http` | 60 | 2,851,709 | 30,041 | 525 |
| `render` | 60 | 2,099,955 | 14,102 | 550 |
| `names` | 60 | 3,276,112 | 4,376 | 516 |
| `records` | 16 | 1,105,426 | 5,580 | 399 |
| `signed` | 16 | 2,388,820 | 4,264 | 438 |
| `heads` | 16 | 1,898,517 | 3,510 | 471 |
| `tree` | 16 | 219,639 | 3,662 | 370 |
| `chunk_lists` | 16 | 112,203 | 2,141 | 104 |
| `grants` | 16 | 588,822 | 3,781 | 469 |
| `keychain` | 16 | 2,261,171 | 5,702 | 288 |
| `car` | 16, twice | 24,615,398 | 1,825 | 484 |
| `git` | 16 | 1,458,042 | 1,399 | 478 |
| `links` | 16 | 2,786,321 | 3,893 | 634 |
| `ipns` | 16 | 2,613,405 | 1,691 | 492 |

`car`, `git`, `links` and `ipns` ran on the code of the session's end, the others on that of its start: of what they
read, the session added only the header `Kunai-Work` and a limit for a request's headers.
`http` and `render` were still finding new edges when their hour ended: `http` 415 (1.4%) in the last 1.7 million inputs, `render` 342 (2.5%) in the last 0.7 million. `names` found 97 (2%) in its last 2.8 million, the last of them at input 2,983,894.

Session 10, 30 seconds for each target, as part of `scripts/verify.sh`: no crash and no hang. The target `names` is new (61,991 inputs, 4,033 edges, 418 MiB),
and `records`, `heads`, `grants`, `tree` and `http` got inputs of this session's formats. The records of schema 2 stay in the corpus as `schema2-*`. The long run was not repeated.

Session 9, 11 minutes for each target on one of four shared cores, with
AddressSanitizer. No crash, no hang and nothing over the memory limit was left at the end; what earlier runs
found is fixed and in `fuzz/regressions`.

| Target | Inputs run | Edges reached | Peak memory, MiB |
| --- | ---: | ---: | ---: |
| `records` | 1,480,756 | 4,953 | 416 |
| `signed` | 2,436,138 | 4,071 | 464 |
| `heads` | 3,198,763 | 2,854 | 452 |
| `tree` | 651,461 | 3,426 | 499 |
| `chunk_lists` | 123,799 | 2,037 | 102 |
| `grants` | 643,927 | 3,643 | 461 |
| `keychain` | 2,029,832 | 5,207 | 226 |
| `car` | 11,782,752 | 1,717 | 423 |
| `git` | 2,436,224 | 1,375 | 531 |
| `links` | 3,216,193 | 3,684 | 695 |
| `ipns` | 2,705,416 | 1,648 | 490 |
| `render` | 733,840 | 12,034 | 530 |
| `http` | 523,495 | 25,705 | 538 |

`tree`, `chunk_lists` and `http` ran a second time for as long after their targets were changed
(199,096, 66,356 and 359,554 inputs; 3,532, 2,075 and 26,874 edges), without a finding.

**What this does not show.** That a target ends quietly after an hour is no proof. A night for `http` and `render`, which have the
most code behind them, is worth more than another short run of all.
