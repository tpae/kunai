# Changelog

What changes for someone who uses or runs kunai. `scripts/release-notes.sh`
takes a version's section for its release; the version is the one in
`Cargo.toml`, and the tag is `v` and that.

## 0.1.0

The first public release. Records are of schema 4, the candidate for v1; records of schema 2 and 3 are read as they are. Nobody outside the project
has reviewed the cryptography yet: see [the threat model](docs/threat-model.md#known-limitations).

### Publishing and sharing

- **Pins:** texts, folders and whole repositories, encrypted on your machine with a key only you hold. Every version is signed and linked to the one before it.
- **Share links** for a whole pin or one path, that end after a time, can be turned off, and can follow a branch or a tag or show one version.
- **Secrets** that the scanner finds stop a link that would show them until you say otherwise.
- **The web app:** paste or drop something, press once, and the link is there and copied.
- **Forks and sources:** `kunai fork` makes a pin of your own from a link that allows it, and says where it is from. `--source` names what a version was made with.
- **Timestamps:** `kunai stamp` and `kunai proof`, through OpenTimestamps and Bitcoin, without trusting the instance.
- **Keys:** a recovery phrase of 24 words, passkeys for the web app, and `kunai key agent` for an agent's own key.

### Git

- `git clone`, `fetch` and `push` with `kunai://` addresses: branches, tags, merges, submodules and signed commits come back with the same IDs.
- `--depth` makes a shallow clone. `kunai prune` removes versions that no branch or tag leads to.

### For agents

- A share link is read with `curl`. `/agents.txt` on every instance says how, and `/agents/skill.md` is a skill file.
- `ETag`, `Prefer: wait` and `<link>/after/<n>` follow a link; `kunai wait` does it without giving the instance the link.
- `kunai mcp` gives an agent kunai's commands as tools.

### Installing

- Binaries of `kunai` and `git-remote-kunai` for Linux (static) and macOS, on x86_64 and arm64, built by GitHub Actions with a provenance attestation: `scripts/install.sh`.
- `kunai check-app <instance>` says whether an instance serves exactly a released build of the web app, and which.

### Running an instance

- `scripts/local.sh` runs the whole site on your computer; `deploy/` has a Compose stack with HTTPS, backups, a replica of the index, alerts and metrics.
- Blocks are on a local disk or in an S3-compatible bucket. Kubo announces them on IPFS.
- Plans limit what pins and accounts may store. The operator can remove, deny and block, and handle reports.
- `kunai-server check` looks at a configuration, and `fsck` at what is stored.
