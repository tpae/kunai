# Scripts

Every script in this directory. **Needs** is what a machine must have beside Rust and git.
**Gate** is the part of `verify.sh` that runs it; "by hand" means that no gate does, and why.

## The gates

| Script | What it does | Needs | Gate |
| --- | --- | --- | --- |
| `verify.sh <gate>` | Every automated check, in gates. A test filter that matches no test fails its gate. `all` runs every gate: a few hours on 4 cores and 25 GB of disk, and it cleans up after each | Docker, Node, Playwright, the Python environment of the vectors | - |
| `setup.sh` | Installs what the gates need, on Debian or Ubuntu | The network | by hand; CI runs it |

| Gate | What it checks | Needs |
| --- | --- | --- |
| `lint` | Formatting, clippy | - |
| `deps` | Advisories, licences, sources | The network |
| `debug` | Every test of every crate | strace |
| `docs` | What the documents name exists | - |
| `release` | The same tests in a release build | - |
| `web` | The committed WebAssembly is what the source gives; the vectors under wasm32 | wasm-bindgen, clang 18 |
| `vectors` | The reference vectors, by a second implementation; the secret scanner on real code | Python |
| `fuzz` | The kept corpus, and half a minute for each target | Nightly Rust, cargo-fuzz |
| `kubo` | The server and git with a real Kubo | Docker |
| `s3` | The same tests with blocks in MinIO; the replica; IPFS's conformance tests | Docker, Go |
| `browser` | Every browser test, and how pages load and move | Node, Playwright |
| `deploy` | The image, Compose, the replica, the alerts | Docker |
| `install` | Both ways to install, and the release scripts | - |
| `agents` | `kunai mcp`, and every command of `docs/agents.md` with Claude Code and Codex | Node, the npm registry |
| `load` | 10,000 pins, a file of 1 GiB, 10,000 held requests | Docker |

## Tests

| Script | What it does | Needs | Gate |
| --- | --- | --- | --- |
| `browser-test.sh [test...]` | The browser tests of `tests/browser`, against a fresh server | Node, Playwright | `browser` |
| `smooth.sh [looks\|motion]...` | How the web app loads and moves, frame by frame | Node, Playwright; a machine with nothing else to do | `browser` |
| `docs-test.sh` | The documents link to files and headings, and name settings, commands, metrics and tests, that exist | - | `docs` |
| `agents-test.sh`, with `agents/client.mjs` | Every command of `docs/agents.md` with Claude Code and Codex, and `kunai mcp` with the client library of the protocol's authors | Node; the npm registry the first time | `agents` |
| `rollback-test.sh` | Rollback detection with the real binaries, for a pin's owner and the holder of a link: publish, back up, publish, restore, refuse, accept, publish again | - | `kubo` |
| `no-server-test.sh` | Vectors, the wasm32 build, and a pin published straight to Kubo and read back through its gateway, with no kunai server | Docker | `kubo` |
| `server-kubo-test.sh` | Server, Kubo and CLI: publish, share, update, turn a link off, unpin, and recovery from the loss of Kubo's data, the block store and the index | Docker | `kubo` |
| `share-links-test.sh` | Share links and secrets: a link that reaches a finding is refused, every address below a link, what a link that was turned off answers, no token in the server's log or files | Docker | `kubo` |
| `kubo-away.sh` | Every write answers quickly while Kubo is stopped or paused, and Kubo has the right pins once it is back | Docker | `kubo` |
| `stranger.sh [image...]` | On a closed network with its own DHT, a stock Kubo that is told only a pin's name finds and fetches all of it over HTTPS | Docker | `kubo` |
| `gateway-conformance.sh` | IPFS's gateway conformance tests that apply to a block address, against the server and the store's own address | Go, MinIO; the network the first time | `s3` |
| `official-test.sh` | Pins that the instance publishes itself, made by its operator with `official-pins.sh` | Node, Playwright | `browser` |
| `compose-test.sh` | The Compose stack, Kubo offline: exposure, the user that is not root, restart, backup and restore after losing the data volume, no token in the logs | Docker, the image | `deploy` |
| `compose-replica-test.sh` | The Compose stack with the replica: the data volume is destroyed under it, restored from the bucket, and goes on | Docker, the image | `deploy` |
| `alerts-test.sh` | Tests `deploy/alerts.yml` with promtool, loads it into a real Prometheus with a server and Litestream behind it, and makes three alerts fire | Docker | `deploy` |
| `install-test.sh` | `install.sh` and the way from source, with a release key of its own | - | `install` |
| `ipns-measure-test.sh` | Checks the tool of `ipns-measure.sh` against a fake gateway with known faults, and runs that script end to end | Docker | `kubo` |
| `scan-corpus.sh [max%]` | False positives of the secret scanner: every source in the cargo registry; fails if more than 0.5% of files are flagged | A cargo registry that a build has filled | `vectors` |
| `fuzz.sh [seconds] [target...]` | Fuzzes every parser; `--minimize` makes the corpus small (`docs/fuzzing.md`) | Nightly Rust, cargo-fuzz | `fuzz` |

## Tests that no gate can run

| Script | What it does | Needs | Gate |
| --- | --- | --- | --- |
| `public-gateway-test.sh publish\|fetch` | A pin published from here, read back through public IPFS gateways (below) | **A server with a public IP**, Kubo online | by hand: needs the public network |
| `ipns-measure.sh setup\|run\|summary` | How fast and how reliably IPNS resolves from outside (below) | **A server with a public IP**, for a week | by hand: takes a week |
| `real-timestamp.sh begin\|finish <directory>` | Sees a timestamp complete in the real Bitcoin chain, and checks it with `kunai proof` and the official OpenTimestamps client | Python, a way to the calendars | by hand: twice, a day apart |

## Measurements

| Script | What it does | Needs | Gate |
| --- | --- | --- | --- |
| `bench.sh <label> [small\|medium\|large]`, with `bench/bench.py`, `bench/git_http.py`, `bench/tables.py` | Kunai beside git on real repositories, for a pin's owner and through a link; writes `target/bench/<label>/` | Docker | by hand |
| `bench/unpin_cost.py` | Times unpins and collections | Docker | by hand |
| `net-bench.sh <label>`, with `bench/net.py`, `bench/panel.cjs`, `bench/net-table.py` | What kunai takes when the server is 20 or 80 ms away and the store as far from it | 10 GB free | by hand: 40 minutes |
| `many-pins.sh [10000]`, with `bench/many-pins.cjs` | That many pins with one seed: the panel, the search and the list's traffic; fails when a target is missed | Node, Playwright | `load` |
| `big-load.sh [GiB] [s3\|local]`, with `bench/big_load.py` | One file of random bytes: upload, kill, resume, unpin, fetch, ranges; fails when a target of `docs/performance.md` is missed | Three times the size in free disk; Docker for `s3` | `load` |
| `scale-test.sh` | A repository of 10,000 files and 200 MiB, in a release build; writes `target/scale-report.json` | Docker | by hand; `git.rs` and `scale.rs` test its limits |
| `git-scale-test.sh` | The same repository through plain git, written to `target/git-scale-report.json` | git 2.36 | by hand |
| `git-history.sh`, with `slow-proxy.py` | Clone, fetch and push of histories of up to 5,000 commits, with a delay if `KUNAI_ROUND_TRIP_MS` is set | - | by hand |
| `import-test.sh <bare repository>` | A whole repository to a new pin and back: times, memory, stored bytes, every object compared, beside `git clone` | - | by hand |
| `load-server.sh <directory> <port>`, `load-index.sh`, `load-kubo.sh`, with `bench/one_server.py` for the tables | What one server carries (`docs/performance.md`): many clients at once, indexes of millions of blocks, Kubo's queue | 25 GB free and Docker for `load-kubo.sh` | by hand: hours |
| `waits-load.sh [10000]` | What requests that wait cost one server, and the time from a publish to the last one's answer | That many open files allowed | `load` |

## What tests and scripts use

| Script | What it does | Needs | Used by |
| --- | --- | --- | --- |
| `kubo-offline.sh start\|stop` | Kubo in Docker, `--offline`, RPC on 127.0.0.1:5001, gateway on 127.0.0.1:8088. `KUNAI_KUBO_CONTAINER`, `KUNAI_KUBO_RPC_PORT` and `KUNAI_KUBO_GW_PORT` give it another name and ports | Docker | Most gates |
| `minio.sh start\|stop\|env` | An S3-compatible store on 127.0.0.1:9100; `eval "$(scripts/minio.sh env)"` makes the server and CLI tests keep their blocks in it | Docker | `s3` `load` |
| `s3-bucket.py` | Makes a bucket whose blocks and names the public can read, and nothing else | Python | `big-load.sh`, `net-bench.sh`, the replica's tests |
| `litestream.sh` | Copies the pinned Litestream out of its image and prints where | Docker | `s3`, `replica.rs` |
| `make-store-fixture.sh`, `make-layout-fixture.sh` | Make a store with the binaries of an older revision, for the tests of migrations | - | by hand, for a new fixture |

## Building, running and releasing

| Script | What it does | Needs | Gate |
| --- | --- | --- | --- |
| `local.sh [start\|status\|stop]` | The whole site with an **online** IPFS node, on http://localhost:8080 | Your own computer, with Docker | by hand |
| `docker-build.sh` | Builds the `kunai:local` image that `deploy/compose.yaml` runs. Behind a proxy that opens TLS, set `KUNAI_BUILD_CA` to its CA bundle | Docker | `deploy` |
| `deploy-fly.sh` | Puts the code that is checked out on kunai.io and waits until it works (`docs/operations/fly.md`) | flyctl, signed in or with `FLY_API_TOKEN` | the job `deploy` in CI |
| `build-web.sh`, with `rustc-remap.sh` | Builds the browser's WebAssembly, the same bytes on every machine | wasm-bindgen, clang | `web` |
| `brand-images.cjs` | Draws the icons and the card for previews of links from the app's mark and font, into `crates/kunai-server/static` | Node, Playwright | by hand, when the mark changes |
| `backup.sh`, `restore.sh` | `docs/operations/backup.md`, `docs/operations/restore.md` | The instance | `deploy` |
| `official-pins.sh` | Publishes the instance's own pages as pins of its operator | The instance and the operator's key | `browser` |
| `release-sign.sh key\|app\|archives\|release\|verify` | `docs/releases.md` | **The owner's own machine**, with the release key | by hand; `install-test.sh` uses it |
| `release-build.sh <directory> <target>...`, `release-notes.sh <tag>` | What `.github/workflows/release.yml` runs for a tag | Linux with zig, or a Mac | the workflow; `install-test.sh` |
| `install.sh` | Installs the newest release of the CLI and the git helper, if the release key signed it | `ssh-keygen` | `s5`, by `install-test.sh` |

## The test against public gateways

This was **not run** yet. It needs:

- A Linux server with a public IP, Rust, and Kubo 0.39 or newer **online**
  (not `--offline`), with TCP and UDP 4001 open to the internet.
- Kubo's RPC on 127.0.0.1:5001, or set `KUNAI_KUBO_API`.

```bash
scripts/public-gateway-test.sh publish
```

This writes a pin of three versions straight into the server's Kubo node and
saves `exit-test.json`. No kunai server is involved. Then, ideally from a different machine with `exit-test.json` copied
over:

```bash
scripts/public-gateway-test.sh fetch https://ipfs.io
scripts/public-gateway-test.sh fetch https://dweb.link
scripts/public-gateway-test.sh fetch https://trustless-gateway.link
```

`fetch` retries each request for up to 30 minutes (`KUNAI_WAIT` seconds) while
the DHT catches up. Passing means: the IPNS record and every block came back
through a public gateway, every hash and signature verified with kunai-core,
the owner's seed decrypted all three versions locally, the history walked back
to version 1, another seed opened none of it, and no block held readable text.

`exit-test.json` holds the seed of a throwaway test pin. Delete it after.

## IPNS measurement

Also **not run** yet. It decides whether IPNS is a headline feature or a
best-effort extra.

Needs the same kind of server as the test above. Optionally, a second Kubo
node on a different network with its RPC reachable from the first server
(over a VPN or SSH tunnel; never expose Kubo RPC publicly).

```bash
scripts/ipns-measure.sh setup
tmux new -s ipns 'scripts/ipns-measure.sh run'   # runs for 7 days
scripts/ipns-measure.sh summary                  # any time, also mid-run
```

What `run` does, for 7 days (`KUNAI_DURATION`):

- Every 15 minutes (`KUNAI_INTERVAL`), probes each test pin through
  `https://ipfs.io`, `https://dweb.link` and `https://trustless-gateway.link`
  (`/ipns/<name>?format=ipns-record`), through delegated routing at
  `https://delegated-ipfs.dev`, and through the second Kubo node if
  `KUNAI_RESOLVER_KUBO` is set (`name/resolve --nocache`). Every record that
  comes back is verified with kunai-core. Resolvers are probed in parallel,
  but each one gets the pins one at a time, so no gateway sees a burst (a
  rate-limit response would look like an IPNS failure).
- Re-puts the same signed records every 12 hours, as kunai-server does.
- Publishes a new version of each pin every 24 hours, then probes again
  10 s, 30 s, 1, 2, 5, 10 and 30 minutes later (`KUNAI_FOLLOWUPS`) until each
  resolver returns it. Regular rounds keep running through that window.

`summary` prints, per resolver: how often it resolved, how often it returned
the newest sequence, latency percentiles, how long updates took to show, and
the errors seen. `summary --json` gives the same as JSON.

The propagation time is an upper bound: the update appeared somewhere between
the previous probe and the one that saw it. With the default follow-ups, a
time of 30 s means "between 10 s and 30 s".

Before trusting a week of data, `scripts/ipns-measure-test.sh` (offline, any machine
with Docker) checks the tool against a fake gateway with known faults: a 4 s
propagation lag, every other request failing, 300 ms of latency, corrupted
records, and an outage. The tool's numbers must match the fake's own log
exactly. It also runs this script end to end. If the tool prints "skipped
probe round", the interval is too short for the timeouts; the default
settings cannot trigger it.

How to read it:

- Resolution above ~99% with freshness close behind: keep IPNS as a headline
  feature.
- Frequent failures or stale results: keep
  signing and publishing records, and describe the signed version chain
  (fetched from any kunai instance) as the guarantee.

`ipns-measure/state.json` contains a throwaway seed for the test pins only.
