# Contributing

Bug reports, fixes and documentation are welcome. For a new feature, or a change of the format, open an issue first: records are signed
and stay readable for ever, so a change there needs more than code.

Report security problems [in private](SECURITY.md).

## Set up

You need Linux or macOS, git 2.36 or newer and [rustup](https://rustup.rs); `rust-toolchain.toml` picks the version of Rust.

```bash
cargo run -p kunai-server -- serve
```

serves on http://localhost:8080 with data in `./data`, without IPFS. To have Kubo beside it, offline, in Docker:

```bash
scripts/kubo-offline.sh start
```

```bash
KUNAI_KUBO_API=http://127.0.0.1:5001 KUNAI_KUBO_OFFLINE=true cargo run -p kunai-server -- serve
```

Then, in another terminal:

```bash
echo '# Notes' | cargo run -p kunai-cli --bin kunai -- --instance http://localhost:8080 publish -
```

The gates need more: Docker, the `wasm32-unknown-unknown` target, `wasm-bindgen-cli`, clang 18, Node with Playwright, and a Python environment. On Debian or
Ubuntu this installs all of it and sets the variables:

```bash
scripts/setup.sh && eval "$(scripts/setup.sh --env)"
```

## Where things are

| Path | What |
| --- | --- |
| `crates/kunai-core` | Records, encoding, keys, encryption, verification, secret scanning. Builds for wasm32 |
| `crates/kunai-server` | HTTP API, pages, block store, Kubo client, IPNS republisher, operator commands |
| `crates/kunai-server/static` | The web app: plain ES modules, styles, fonts, and the committed WebAssembly |
| `crates/kunai-cli` | `kunai`, and the git remote helper `git-remote-kunai` |
| `crates/kunai-render` | Markdown and code rendering, sanitized |
| `crates/kunai-wasm`, `kunai-render-wasm`, `kunai-pick-wasm` | The browser builds of core, render and the `.gitignore` matcher |
| `fuzz` | Fuzz targets and their corpus |
| `tests/browser`, `scripts` | Browser tests; gates, measurements and operations ([scripts/README.md](scripts/README.md)) |
| `deploy` | Compose files, Caddy, systemd, alerts, and how kunai.io runs |
| `docs` | [What each document is for](docs/README.md) |

Start with [docs/architecture.md](docs/architecture.md). [docs/protocol.md](docs/protocol.md) is the format.

## Test

```bash
cargo test -p kunai-core -p kunai-server -p kunai-cli
```

```bash
scripts/verify.sh lint
```

`scripts/verify.sh <gate>` runs one gate and ends with 0 only when all of it passed; without an argument it lists them. Run the gates that your change
concerns:

| You changed | Run |
| --- | --- |
| Anything | `lint`, `debug` |
| `kunai-core`, or a dependency | `vectors`, `web`, `deps` |
| A parser | `fuzz` |
| The web app | `browser` |
| The block store or Kubo | `kubo`, `s3` |
| Documents, settings, commands or metrics | `docs` |
| `deploy`, the Dockerfile | `deploy` |
| `install.sh`, the release scripts | `install` |

`scripts/verify.sh all` takes a few hours on 4 cores. When something in the setup fails: [docs/troubleshooting.md](docs/troubleshooting.md#tests).

## Pull requests

- One change each. A bug fix comes with a test that fails without it.
- The documents are part of the change: what the code does is in `docs/`, and a user notices something only if `CHANGELOG.md` says so.
- A comment says why, not what.
- New dependencies need a reason and a licence that `deny.toml` allows ([docs/dependencies.md](docs/dependencies.md)).
- Never commit a key, a real share link, or build output other than the WebAssembly that `scripts/build-web.sh` writes.

By contributing you agree that your work is under the [MIT licence](LICENSE).
