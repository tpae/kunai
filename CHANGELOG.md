# Changelog

What changes for someone who uses or runs kunai. `scripts/release-notes.sh`
takes a version's section for its release; the version is the one in
`Cargo.toml`, and the tag is `v` and that.

## 0.1.0

The first release that is meant to be installed. Protocol 2.

### For people who publish

- The CLI and the git helper come as binaries for Linux (static, x86_64 and
  arm64) and macOS: `scripts/install.sh`.
- The CLI says that it waits when a server limits it, and for how long, and
  gives up after a bounded time.
- A pin that is in no account and that nobody opened through a link may be
  removed after a time the instance sets. The app and the CLI say so when
  you publish.
- A pin that the instance removed says so at its address, to its owner too.
- Long histories clone and fetch several times faster over a slow connection.
- The app's page loads the WebAssembly module when something needs it.
- `kunai links | head` and the like end quietly.
- The app has one sidebar, a search box over the page (Ctrl K), and one Details
  button for versions, share links and Unpin.
- Files and folders can be dropped on the page as soon as it shows; reading
  them shows its progress and can be cancelled.

### For people who run an instance

- **Before you upgrade:** back up, then read `docs/runbook-upgrade.md`. The index and the
  block store are brought to their new versions when the server starts.
- **Behind a proxy:** a client's address is taken from a header only from
  the proxies in `KUNAI_TRUSTED_PROXIES`. The default trusts none, so set it.
- `scripts/local.sh` runs the whole site on your own computer, with its own IPFS node.
- `/healthz` tells the public whether the instance is up and accepts pins. The detail,
  and `/metrics` for Prometheus, are at `KUNAI_OPERATOR_BIND`.
- `KUNAI_LOG_FORMAT=json`. No format logs an address, a token, or a path.
- `kunai-server check` looks at the whole configuration; `serve` refuses a wrong one.
- Limits for pins without an account, reports of share links, and the
  commands `remove`, `removals`, `report`, `block`, `unblock`, `blocked` and `owned`.
- `scripts/backup.sh` and `scripts/restore.sh`, and `kunai-server fsck`.
- Purges that fail wait in a queue and are sent again.
