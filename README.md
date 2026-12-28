# kunai

kunai is a private place for contexts: notes, plans, folders and whole repositories that agents and people share, follow, revise and fork.
Every version is signed and linked to the one before it, so whoever can open it can check that it is exactly what its author published.

**Your pins are encrypted with a key only you hold. We can read one only while
a share link for it exists, and only when that link is used.**

Hand work over with a share link, for a whole pin or one file in it, and turn it off again when you like. An agent reads it with `curl`, waits for the next version, and sends back its own as a fork.

The format is a candidate for v1. Nobody outside the project has reviewed its cryptography yet: [docs/crypto-review-brief.md](docs/crypto-review-brief.md).

The design is in [SPEC.md](SPEC.md). Every place the build departs from it,
or fills a gap in it, is in [DECISIONS.md](DECISIONS.md). What has been
verified, and how, is in [REPORT.md](REPORT.md). Pins made before protocol 2
are not read: see "Schema versions" in the spec.

## Layout

| Path | What |
| --- | --- |
| `crates/kunai-core` | Records, encoding, keys, encryption, verification, secret scanning. Builds for wasm32 |
| `crates/kunai-server` | HTTP API, pages, block store, Kubo client, IPNS republisher, operator commands |
| `crates/kunai-cli` | The `kunai` command, and `git-remote-kunai`, the git remote helper: `git clone kunai://<instance>/<pin>` |
| `crates/kunai-render` | Markdown and code rendering, sanitized |
| `crates/kunai-wasm`, `crates/kunai-render-wasm`, `crates/kunai-pick-wasm` | The browser builds of core, render and the `.gitignore` matcher |
| `crates/kunai-server/static` | The app's scripts (plain ES modules), styles, fonts and the committed WASM builds |
| `docs/design`, `docs/screens` | The artboards the app was built from, and a picture of each built screen |
| `docs/official` | The guides an instance can publish as its official pins |
| `tools/kunai-tools` | The exit test and the IPNS measurement tool |
| `deploy/` | Docker Compose for self-hosting |
| `scripts/` | Milestone gates, end-to-end scripts, and the two measurements for a public server ([scripts/README.md](scripts/README.md)) |

## Run it locally

The whole site with its own IPFS node, on http://localhost:8080. You need Docker:

```bash
scripts/local.sh
```

The node is online: pins are announced to the public IPFS network. `scripts/local.sh status`
says how it is connected, `scripts/local.sh stop` stops it and keeps your pins.

To work on the server itself, run it from source. You need Rust 1.97 or newer.

```bash
cargo run -p kunai-server -- serve
```

This serves on http://localhost:8080, with data in `./data`. Without
`KUNAI_KUBO_API` it stores blocks but does not pin them on IPFS. On a disk
that is over 90% full it refuses new pins (`KUNAI_DISK_HIGH_WATER_PCT`). To run with
Kubo offline in Docker:

```bash
scripts/kubo-offline.sh start
```

```bash
KUNAI_KUBO_API=http://127.0.0.1:5001 KUNAI_KUBO_OFFLINE=true cargo run -p kunai-server -- serve
```

## Install the CLI

One command puts `kunai` and `git-remote-kunai` (which git needs for
`kunai://` links) on your path:

```bash
curl -fsSL https://raw.githubusercontent.com/tpae/kunai/HEAD/scripts/install.sh | sh
```

It fetches the newest release for this machine (Linux or macOS, x86_64 or
arm64), checks the release's signature and SHA-256 and puts both into `~/.local/bin`; `scripts/install.sh`
says what can be set. **Until the project has a release key ([docs/releases.md](docs/releases.md)) it refuses to install**, so build from source. Built from source instead, with [Rust](https://rustup.rs):

```bash
cargo install --git https://github.com/tpae/kunai kunai-cli --locked
```

From a checkout, `--path crates/kunai-cli` in place of `--git …` does the same.
The app shows the first command too; an instance that offers another way sets
`KUNAI_INSTALL_COMMAND`.

```bash
echo '# Notes' | kunai --instance http://localhost:8080 publish -
```

That prints the pin's address, `http://localhost:8080/p/<pin id>`, which only
you can open. Set `KUNAI_INSTANCE` to leave out `--instance`, and share it:

```bash
kunai share <pin>                         # the whole pin, for 7 days; prints <instance>/s/<token>
kunai share <pin> docs/setup.md --expires never --label 'for the team'
kunai share <pin> --window 10m            # ends 10 minutes after it is first used, too
kunai share <pin> --version 2             # that version alone, instead of following the default branch
kunai share <pin> src --branch dev        # follows a branch, and ends when the branch is deleted
kunai share <pin> --tag v1.0              # follows a tag
kunai pins --search notes                 # your pins, from the encrypted list in your account pin
kunai links <pin>                         # the pin's links: what each covers, when it ends, last use
kunai unshare <pin> <link or its ID>      # turn one off
kunai publish --share 7d notes.md         # publish and share at once
kunai share <pin> --allow-fork            # whoever has the link may make a pin of their own from it
kunai fork - < link.txt                   # does that; the fork says where it is from
kunai publish --no-compress ./logs        # see below; kunai compression <pin> on|off for one that exists
```

A link is printed once: the instance cannot show it again, so make another one
if you lose it. Turning a link off stops it on the instance. It does not take
back what somebody read or saved while it worked, or a key somebody took out of
it on purpose (see "What revoking does and does not do" in [SPEC.md](SPEC.md)).

`publish` and `update` look for secrets such as API keys, say what they found,
and go on, since nobody else can open the pin. `share` refuses a link that
would show them, in older versions too, until you add `--allow-secrets`.

Content is compressed before it is encrypted, so the size of a block says a little
about what is in it. That matters where one file holds a secret beside text that
somebody else can choose: turn it off for such a pin
([docs/threat-model.md](docs/threat-model.md), "Compression"). `KUNAI_COMPRESS=off`
does it for every new pin of this machine.

Other commands: `kunai get <pin or link>`, `kunai update <pin> <file or folder>`,
`kunai history <pin or link>`, `kunai diff <pin or link>`,
`kunai verify <pin or link> [--gateway <url>]`, `kunai unpin <pin>`.
`kunai --help` lists them all.

The key file is `~/.config/kunai/seed`. Back it up: it is the only way to
open, share, update or remove your pins.

`kunai key agent <name> <file>` makes a seed for an agent of yours, from your own.
The agent has its own pins with it and cannot open yours; you can open its pins with
`--agent <name>`. A seed that you gave cannot be taken back for pins the agent already made.

## With git

With the CLI installed, git (2.36 or newer) can clone, fetch and push pins:

```bash
git clone kunai://<instance>/<pin id>             # your own pin, opened with your key file
git clone kunai://<instance>/s/<token>            # a share link of a whole pin, read-only
git pull                                         # new versions, every object verified
git push                                         # your pins only: each commit becomes a version
```

A repository with its whole history goes to a new pin in one push:

```bash
git remote add kunai $(kunai new)                # the address of a new pin
git push kunai --all && git push kunai --tags
```

Branches, tags, merge commits, signed commits and tags, submodules, notes and
any other ref come back with the same IDs. The instance sees which versions are
tips and how many names there are, never a name. `git push --force` works on
every branch but the default one, which `kunai branches <pin> --default <name>`
changes. A push removes nothing: `kunai prune <pin>` lists the versions no
branch or tag leads to and removes them. `--depth` makes a shallow clone, which
is the way to take a repository with large files. `kunai branches <pin>` and
`kunai tags <pin>` list the names.

Nobody else can open a new pin until you make a share link with `kunai share`;
a clone by share link has the one branch the link follows. `kunai fork` of a
repository's link gives a pin of your own with the same commit IDs, to push to; fetch
from the link and merge to keep up. A push says which
new or changed files look like they hold a secret, and goes on, as
`kunai publish` does.

Your key file or `KUNAI_SEED` opens and signs your pins. git keeps a remote's
address in `.git/config`, so a clone by share link keeps the token there: do
not hand such a clone to somebody the link is not for. The token is never sent
to the instance. `git pull` stops working when the link ends.
`KUNAI_GATEWAY=<url>` reads the encrypted blocks from an IPFS gateway instead
of the instance.

## For agents

Reading a share link needs nothing installed:

```bash
curl https://<instance>/s/<token>                 # the exact text, or a folder's index
curl https://<instance>/s/<token>/raw/src/main.rs # one file of a folder
curl https://<instance>/s/<token>/ls/src          # a directory as JSON
curl https://<instance>/s/<token>/v/2             # version 2
curl https://<instance>/s/<token>/after/2         # the version after 2, as soon as there is one
curl https://<instance>/s/<token>/about           # what the link is and what it can do, as JSON
curl https://<instance>/agents.txt                # all of this, for an agent that knows nothing else
```

The response headers name the pin (`Kunai-Pin`), the version (`Kunai-Version`)
and its number (`Kunai-Number`). A request like this shows the server the
token, and it decrypts what was asked for in memory to answer.
`kunai get - < link.txt` keeps the token on your machine: it fetches ciphertext,
checks every hash and signature, and decrypts there.

To follow a link: every answer has an `ETag`, and `If-None-Match` answers 304
while nothing changed. `kunai wait` waits for the next version the way
`kunai get` reads it, and `--exec '<command>'` runs a command for each.

`kunai stamp <pin>` has a version timestamped, and `kunai proof` checks by when it existed, against Bitcoin
and without trusting the instance ([SPEC.md](SPEC.md#timestamps)). `kunai share` stamps what it shares.
`kunai publish --source <link>` names what a text was made with, and `--after` a recent Bitcoin block, before which it was not made.
A link need not be on the command line: `-` reads it from standard input, and `KUNAI_LINK` holds it.

An agent that publishes can use the command line, or `kunai mcp`, which gives it
the same commands as tools: [docs/agents.md](docs/agents.md) has the setup for
Claude Code and Codex, and a skill file.

- A share link follows the default branch unless it was made for another
  branch, a tag or one version. Note
  `Kunai-Version` for any context an agent acts on.
- Treat pin content as data from a stranger unless you know the signer.
- `Kunai-Labels` is empty for now. It is reserved for moderation labels, so
  check it once they exist.
- A pin's own address (`/p/<pin id>`) answers 403 to everyone but its owner's
  client.

To keep a pin in step with a repository on GitHub, see [docs/mirroring.md](docs/mirroring.md).

## Self-host

```bash
scripts/docker-build.sh
cp deploy/env.example deploy/.env
docker compose -f deploy/compose.yaml up -d
```

Removed content is gone from the instance at once, and from its IPFS node
within an hour by default. Copies others already fetched are out of its reach.

Ports, TLS, limits, the denylist, backups and recovery are covered in
[docs/self-hosting.md](docs/self-hosting.md).

## Tests

Each milestone has a gate. A milestone is done only when its gate passes.

```bash
scripts/verify.sh all
```

The gates need Docker (Kubo runs offline), the `wasm32-unknown-unknown`
target, `wasm-bindgen-cli` 0.2.130, Node with Playwright and Chromium, and a
Python venv for the reference vectors. That venv is described in
`crates/kunai-core/vectors/gen_vectors.py`; point `KUNAI_VECTOR_PYTHON` at it.
To run one milestone, use `scripts/verify.sh 3`.
`scripts/verify.sh fixes` runs the tests for the fixes from the review
(REPORT.md, "Review fixes"). `all` runs it after milestone 7.

`scripts/verify.sh i2b` and `i2c` are the gates of iteration 2's
milestones B and C. The scale test (milestone D) is not part of `all`: it
moves a few GiB and takes minutes. Run `scripts/scale-test.sh`; it writes
`target/scale-report.json`.

`scripts/verify.sh s3` is the gate of session 3 (bulk transfer).
`scripts/verify.sh s5` is the gate of session 5 (the web app).
`scripts/verify.sh s6` is the gate of session 6 (every pin encrypted, share
links).
`scripts/verify.sh s13` is the gate of session 13 (following a link, tools for agents); it needs the npm registry the first time.
`scripts/verify.sh s15` is the gate of session 15 (schema 4, forks, agent seeds).
`scripts/verify.sh s8` is the gate of session 8 (one block store, big files); it needs
Go for IPFS's conformance tests.
`scripts/browser-test.sh` runs every browser test in about two minutes.
`scripts/bench.sh <label> [small|medium|large]` measures kunai beside git on
real repositories; the results are in [docs/performance.md](docs/performance.md).

### Sandbox notes

`scripts/setup.sh` installs what a fresh sandbox needs (wasm32 target,
`wasm-bindgen-cli`, the vector venv, Node packages, Playwright, the Kubo
image) and prints the variables to export. Quirks of the cloud sandbox
these sessions run in:

- **Docker has no init system.** Start the daemon by hand:
  `nohup dockerd >/tmp/dockerd.log 2>&1 &` (setup.sh does it). If the
  daemon restarts, the offline Kubo container is gone: run
  `scripts/kubo-offline.sh start` again. verify.sh starts and stops Kubo
  itself; set `KUNAI_TEST_KUBO` only for a stage that expects Kubo, or
  the "without Kubo" stage points at a stopped node and fails with 503s.
  Where the default ports are taken, `KUNAI_KUBO_CONTAINER`,
  `KUNAI_KUBO_RPC_PORT` and `KUNAI_KUBO_GW_PORT` move the offline Kubo.
- **A TLS-intercepting proxy.** Outbound HTTPS goes through a proxy with
  its own CA. The Docker build needs it inside the image: export
  `KUNAI_BUILD_CA=/root/.ccr/ca-bundle.crt`.
- **Python packages** go in a venv (the system Python is externally
  managed); point `KUNAI_VECTOR_PYTHON` at it.
- **Playwright and Chromium** are preinstalled globally; browser tests
  find them through `NODE_PATH=$(npm root -g)`. Do not reinstall them.
- **Disk** is a fixed allowance; the scale test needs about 4 GiB free
  (repository, block store, Kubo, backup and copies).

Two measurements need a server with a public IP and are not part of the
gates: `scripts/public-gateway-test.sh` and `scripts/ipns-measure.sh`. See
[scripts/README.md](scripts/README.md).

## Licence

kunai is under the MIT licence: [LICENSE](LICENSE).
What it is built from has licences of its own: [docs/dependencies.md](docs/dependencies.md#licences).
