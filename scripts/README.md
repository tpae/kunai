# Scripts

| Script | Where to run | What it does |
| --- | --- | --- |
| `local.sh [start\|status\|stop]` | Your own computer, with Docker | The whole site with an **online** IPFS node, on http://localhost:8080 |
| `kubo-offline.sh start\|stop` | Anywhere with Docker | Kubo in Docker, `--offline`, RPC on 127.0.0.1:5001, gateway on 127.0.0.1:8088 |
| `m1-offline.sh` | Anywhere with Docker | Milestone 1 without a network: vectors, wasm32 build, Kubo interop, private pin published straight to Kubo then read back through Kubo's gateway |
| `exit-test.sh` | **A server with a public IP** | The real exit test against public IPFS gateways |
| `ipns-measure.sh` | **A server with a public IP**, for a week | Milestone 2: how fast and how reliably IPNS resolves from outside |
| `m2-check.sh` | Anywhere with Docker | Milestone 2 offline: checks the measurement tool against a fake gateway with known faults, and runs `ipns-measure.sh` end to end |
| `verify.sh 1\|2\|3\|4\|5\|6\|7\|fixes\|i2m0\|i2b\|i2c\|s2\|all` | Anywhere with Docker, Node and Playwright | The milestone gates: every automated check for a milestone. A milestone is done only when its gate passes |
| `browser-test.sh` | Anywhere with Node and Playwright | Headless Chromium tests against a fresh kunai-server |
| `scale-test.sh` | Anywhere | Iteration 2's repository scale test (10,000 files, ~200 MiB), release build; writes `target/scale-report.json` |
| `git-scale-test.sh` | Anywhere with git 2.36+ | The same repository through plain git: clone, push and fetch times, written to `target/git-scale-report.json` |
| `m6-e2e.sh` | Anywhere with Docker | Milestone 6 with the real binaries: secret refusal in `publish --public` and `update`, key file formats, share-link rotation on every link form |
| `docker-build.sh` | Anywhere with Docker | Builds the `kunai:local` image that `deploy/compose.yaml` runs. Behind a TLS-intercepting proxy, set `KUNAI_BUILD_CA` to its CA bundle |
| `m7-compose.sh` | Anywhere with Docker | Milestone 7: runs the Compose stack (Kubo offline) and checks exposure, the non-root user, restart, backup and restore after losing the data volume, and logs |
| `make-index-fixture.sh <rev> <dir>` | Anywhere with git and Rust | Builds an older revision in a git worktree and writes an index it made, for migration tests. The index-v0 and index-v1 fixtures were retired with the record format change (DECISIONS D73) |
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

This writes a private pin straight into the server's Kubo node (version 1,
version 2, a revoke, version 3) and saves `exit-test.json`. No kunai server is
involved. Then, ideally from a different machine with `exit-test.json` copied
over:

```bash
scripts/exit-test.sh fetch https://ipfs.io
scripts/exit-test.sh fetch https://dweb.link
scripts/exit-test.sh fetch https://trustless-gateway.link
```

`fetch` retries each request for up to 30 minutes (`KUNAI_WAIT` seconds) while
the DHT catches up. Passing means: the IPNS record and every block came back
through a public gateway, every hash and signature verified with kunai-core,
the pin decrypted locally, the pre-revocation link key fails, and version 3
cannot be read with anything from before the revoke.

`exit-test.json` holds the link keys of a throwaway test pin. Delete it after.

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
