# Fuzzing

Every parser of data that can come from a stranger has a target in `fuzz/`:

| Target | What it reads |
| --- | --- |
| `records` | Every request body and signed record, as bytes from the network |
| `signed` | A version record its owner signed, whatever is in it, with its sealed metadata |
| `heads` | A signed head record, its IPNS record and state |
| `tree` | Directories whose sealed entries, links and nesting are the input |
| `chunk_lists` | Chunk lists that name each other, read as a file and by range |
| `grants` | A grant, and what its token opens |
| `keychain` | The passkey's sealed keychain and its requests; the account's own files |
| `car` | A CAR stream in pieces |
| `git` | Commit and tree objects, names and paths of a repository |
| `links` | Addresses, share-link paths, tokens, IDs, ranges, remote URLs |
| `ipns` | IPNS records |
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

`fuzz/corpus` is the smallest set of inputs that reaches everything reached so far.
An ordinary test on the stable compiler runs all of it (`cargo test
--no-default-features` in `fuzz/`), as does CI on every push, before a short run of each
target. An input that ever failed is kept in `fuzz/regressions/<target>` and runs with
them. After a long run, `scripts/fuzz.sh --minimize` makes the corpus small again.
