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
--no-default-features` in `fuzz/`), as does CI once a month, before a short run of each
target. An input that ever failed is kept in `fuzz/regressions/<target>` and runs with
them. After a long run, `scripts/fuzz.sh --minimize` makes the corpus small again.

An input is kept only for an edge that no other input reaches: about 4,700 files, which the tests run in seconds.

## What was run

Every target ran for at least ten minutes with AddressSanitizer on the current formats, or on formats it reads that have not changed
since. `http` and `render`, which have the most code behind them, also ran for three hours each.

| Target | Inputs run | Edges reached | Peak memory, MiB |
| --- | ---: | ---: | ---: |
| `http`, 3 hours | 10,936,914 | 31,345 | 524 |
| `render`, 3 hours | 4,573,360 | 15,490 | 608 |
| The others, 10 to 60 minutes each | 0.1 to 24.6 million | 1,399 to 7,077 | 104 to 634 |

No crash, no hang and nothing over the memory limit is open. What earlier runs found is fixed and in `fuzz/regressions`.

**What this does not show.** That a target ends quietly after an hour is no proof. `http` and `render` were still
reaching new code when their time was up, so a night for those two is worth more than another short run of all.
