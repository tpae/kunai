# Scripts

| Script | Where to run | What it does |
| --- | --- | --- |
| `local.sh [start\|status\|stop]` | Your own computer, with Docker | The whole site with an **online** IPFS node, on http://localhost:8080 |
| `kubo-offline.sh start\|stop` | Anywhere with Docker | Kubo in Docker, `--offline`, RPC on 127.0.0.1:5001, gateway on 127.0.0.1:8088. `KUNAI_KUBO_CONTAINER`, `KUNAI_KUBO_RPC_PORT` and `KUNAI_KUBO_GW_PORT` give it another name and ports, also in the scripts below that start it |
| `m1-offline.sh` | Anywhere with Docker | Milestone 1 without a network: vectors, wasm32 build, Kubo interop, a pin published straight to Kubo, then read back by its owner through Kubo's gateway |
| `exit-test.sh` | **A server with a public IP** | The real exit test against public IPFS gateways |
| `ipns-measure.sh` | **A server with a public IP**, for a week | Milestone 2: how fast and how reliably IPNS resolves from outside |
| `m2-check.sh` | Anywhere with Docker | Milestone 2 offline: checks the measurement tool against a fake gateway with known faults, and runs `ipns-measure.sh` end to end |
| `verify.sh 1\|2\|3\|4\|5\|6\|7\|fixes\|i2m0\|i2b\|i2c\|s2\|s3\|s4\|s5\|s6\|s7\|s8\|s9\|s10\|s11\|s12\|s13\|s14\|s15\|s16\|lint\|deps\|debug\|release\|web\|fuzz\|all` | Anywhere with Docker, Node and Playwright | The milestone gates: every automated check for a milestone. A milestone is done only when its gate passes. A test filter that matches no test fails its gate. `all` is one run of every gate: about three hours on 4 cores, and 25 GB of disk (22 at the most in session 11, from an empty `target/`; each run prints what it took). It cleans up after each gate |
| `make-store-fixture.sh` | Anywhere with git | Made the stores of sessions 14 and 15 that `stores.rs` opens, with those sessions' own binaries. Not needed again unless a store has to hold more |
| `real-timestamp.sh begin\|finish <directory>` | Anywhere with Python and a way to the calendars, twice, a day apart | Sees a timestamp complete in the real Bitcoin chain, and checks it with `kunai proof` and with the official OpenTimestamps client |
| `browser-test.sh` | Anywhere with Node and Playwright | Headless Chromium tests against a fresh kunai-server |
| `scale-test.sh` | Anywhere | Iteration 2's repository scale test (10,000 files, ~200 MiB), release build; writes `target/scale-report.json` |
| `git-scale-test.sh` | Anywhere with git 2.36+ | The same repository through plain git: clone, push and fetch times, written to `target/git-scale-report.json` |
| `older-stores.sh <dir> [<rev>...]` | Anywhere with git and Rust | Builds the last kunai of each of sessions 9 to 13, or of the revisions named, has it write a store, and reads, checks and goes on with that store with the kunai of the checkout |
| `m0-rollback.sh` | Anywhere | Rollback detection with the real binaries, for a pin's owner and for the holder of a share link: publish, back up, publish, restore, refuse, accept, publish again |
| `m3-e2e.sh` | Anywhere with Docker | Server, Kubo and CLI with the real binaries: publish, share, update, turn a link off, unpin, and recovery from the loss of Kubo's data, the block store and the index |
| `m6-e2e.sh` | Anywhere with Docker | Share links and secrets with the real binaries: a share link that reaches a finding is refused, every address below a link, what a link that was turned off answers, no token in the server's log or files, key file formats |
| `kubo-away.sh` | Anywhere with Docker | Every write answers quickly while Kubo is stopped or paused, and Kubo has the right pins once it is back |
| `minio.sh start\|stop\|env` | Anywhere with Docker | An S3-compatible store (MinIO) on 127.0.0.1:9100; `eval "$(scripts/minio.sh env)"` makes the server and CLI tests keep their blocks in it |
| `gateway-conformance.sh` | Anywhere with Go, and the network the first time | IPFS's gateway conformance tests that apply to a block address, against the server and, with MinIO running, against the store's own address |
| `stranger.sh [image...]` | Anywhere with Docker | On a closed network with its own DHT, a stock Kubo that is told only a pin's name finds and fetches all of it over HTTPS |
| `big-load.sh [GiB] [s3\|local]` | Anywhere with Docker (for `s3`) and three times the size in free disk | One file of random bytes: upload, kill, resume, unpin, fetch, ranges; fails if a target of `docs/performance.md` is missed |
| `docker-build.sh` | Anywhere with Docker | Builds the `kunai:local` image that `deploy/compose.yaml` runs. Behind a TLS-intercepting proxy, set `KUNAI_BUILD_CA` to its CA bundle |
| `m7-compose.sh` | Anywhere with Docker | Milestone 7: runs the Compose stack (Kubo offline) and checks exposure, the non-root user, restart, backup and restore after losing the data volume (without share links, or with `--keep-grants`), and that no token is in the logs |
| `make-index-fixture.sh <rev> <dir>` | Anywhere with git and Rust | Builds an older revision in a git worktree and writes an index it made, for migration tests. Only for revisions before protocol 2, whose CLI it drives; its fixtures now test that such an index is refused |
| `bench.sh <label> [small\|medium\|large]` | Anywhere with Docker | Measures kunai beside git on real repositories, for a pin's owner and through a share link; writes `docs/bench/<label>/`. `bench/tables.py` makes the tables, `bench/unpin_cost.py` times unpins and collections |
| `many-pins.sh [10000]` | Anywhere with Node and Playwright | Publishes that many pins with one seed and measures the panel, the search and the list's traffic in the browser and the CLI; fails when a target is missed |
| `net-bench.sh <label>` | Anywhere, with 10 GB free | What kunai takes when the server is 20 or 80 ms away and the store as far from it, on local disk and MinIO; writes `docs/bench/session-12/<label>.json`. `bench/net-table.py` makes the table |
| `load-server.sh <dir> <port>`, `load-index.sh`, `load-kubo.sh` | Anywhere; `load-kubo.sh` with Docker, and 25 GB free for its largest run | What one server carries (`docs/scaling.md`): requests from many clients at once, indexes of millions of blocks, Kubo's queue. `bench/one_server.py` makes the tables |
| `agent-trials.mjs` | Anywhere with Node and a signed-in `claude` | Gives a model one sentence and kunai, from an empty home and with an instance of its own, and writes down each step that it takes. In no gate: it costs money |
| `agents-test.sh` | Anywhere with Node, and the npm registry the first time | Runs every command of `docs/agents.md` with Claude Code and Codex, and drives `kunai mcp` with the client library of the protocol's authors |
| `waits-load.sh [10000]` | Anywhere, with that many open files allowed | What requests that wait cost one server: memory for each, and the time from a publish to the last one's answer |
| `git-history.sh` | Anywhere with git | Clone, fetch and push of histories of up to 5,000 commits, with a delay to the server if `KUNAI_ROUND_TRIP_MS` is set |
| `import-test.sh <bare repository>` | Anywhere with git | A whole repository to a new pin, in steps and at once, and back: times, memory, stored bytes, every object compared, beside `git clone` |
| `fuzz.sh [secs] [target...]` | Anywhere with a nightly Rust and cargo-fuzz | `docs/fuzzing.md` |
| `backup.sh`, `restore.sh` | The instance | `docs/runbook-backup.md`, `docs/runbook-restore.md` |
| `release-sign.sh key\|app\|archives\|release\|verify` | **The owner's own machine**, with the release key | `docs/releases.md` |
| `install.sh` | Anybody's machine, with `ssh-keygen` | Installs the newest release of the CLI and the git helper, if the release key signed it. `install-test.sh` tests it and the way from source |
| `release-build.sh <dir> <target>...`, `release-notes.sh <tag>` | Linux with zig, or a Mac | What `.github/workflows/release.yml` runs for a tag |
| `litestream.sh` | Anywhere with Docker | Copies the pinned Litestream out of its image and prints where; `replica.rs` needs it in `KUNAI_LITESTREAM_BIN` |
| `s11-replica-compose.sh` | Anywhere with Docker, after `docker-build.sh` | The Compose stack with the replica: the data volume is destroyed under it, restored from the bucket, and goes on |
| `s11-alerts.sh` | Anywhere with Docker | Tests `deploy/alerts.yml` with promtool, loads it into a real Prometheus with a server and Litestream behind it, and makes three alerts fire |
| `docs-test.sh` | Anywhere | The documents name files, settings, commands, metrics and tests that exist |
| `scan-corpus.sh [max%]` | Anywhere (after a build fills the cargo registry) | Secret-scanner false positives: scans every crate source in the cargo registry; fails if more than 0.5% of files are flagged |

## The real exit test (milestone 1)

This was **not run** in the sandbox the project was built in, which has no
IPFS network. It needs:

- A Linux server with a public IP, Rust, and Kubo 0.39 or newer **online**
  (not `--offline`), with TCP and UDP 4001 open to the internet.
- Kubo's RPC on 127.0.0.1:5001, or set `KUNAI_KUBO_API`.

```bash
scripts/exit-test.sh publish
```

This writes a pin of three versions straight into the server's Kubo node and
saves `exit-test.json`. No kunai server is involved. Then, ideally from a different machine with `exit-test.json` copied
over:

```bash
scripts/exit-test.sh fetch https://ipfs.io
scripts/exit-test.sh fetch https://dweb.link
scripts/exit-test.sh fetch https://trustless-gateway.link
```

`fetch` retries each request for up to 30 minutes (`KUNAI_WAIT` seconds) while
the DHT catches up. Passing means: the IPNS record and every block came back
through a public gateway, every hash and signature verified with kunai-core,
the owner's seed decrypted all three versions locally, the history walked back
to version 1, another seed opened none of it, and no block held readable text.

`exit-test.json` holds the seed of a throwaway test pin. Delete it after.

## IPNS measurement (milestone 2)

Also **not run** here. It decides whether IPNS is a headline feature or a
best-effort extra (spec, "Validation plan" item 2 and "Open decisions").

Needs the same kind of server as the exit test. Optionally, a second Kubo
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

Before trusting a week of data, `scripts/m2-check.sh` (offline, any machine
with Docker) checks the tool against a fake gateway with known faults: a 4 s
propagation lag, every other request failing, 300 ms of latency, corrupted
records, and an outage. The tool's numbers must match the fake's own log
exactly. It also runs this script end to end. If the tool prints "skipped
probe round", the interval is too short for the timeouts; the default
settings cannot trigger it.

How to read it:

- Resolution above ~99% with freshness close behind: keep IPNS as a headline
  feature.
- Frequent failures or stale results: follow the spec's fallback. Keep
  signing and publishing records, and describe the signed version chain
  (fetched from any kunai instance) as the guarantee.

Send back `ipns-measure/probes.csv` and the output of `summary` and `summary --json`.
`ipns-measure/state.json` contains a throwaway seed for the test pins only.
