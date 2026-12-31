# Changelog

What changes for someone who uses or runs kunai. `scripts/release-notes.sh`
takes a version's section for its release; the version is the one in
`Cargo.toml`, and the tag is `v` and that.

## 0.1.0

The first release that is meant to be installed. Protocol 2, and records of schema 4, the candidate for v1. Records of schema 2 and 3 are read as they are.

**Update instances first, then clients.** A kunai from before does not open a pin once a newer one has changed it: it says "unsupported schema 4: made by a newer kunai" and shows nothing.
Links go on working in a browser and with `curl`. A newer CLI cannot publish to an instance from before.

**The licence is MIT.**

### A smaller web app

- **One press gives a link.** Paste, or drop a file or a folder, press once: the link is there and copied. It ends in 7 days, or in 1 hour, 1 day or never. The instance can read a pin while a link to it lives, so for one made in the browser that is from the start; `kunai publish` still makes none.
- A thin bar replaces the sidebar, and icons replace most words. Pages load less, and your own pins open sooner.
- **Gone from the web, still in the CLI and git:** branches, comparing, editing or deleting single files, forks, timestamps, locking out past readers (`kunai rekey`), making a recovery phrase (`kunai key phrase`), removing one version (`kunai unpin --version`), and links with a label, for a branch, or that end after the first use.
- **Gone altogether from the web:** favorites, saving links, the form for a profile. What an account holds of these is kept, and links that were saved are still listed at `/pins`.

### Being found

- An icon for the browser's tab and a phone's home screen, and a card for previews of links. The preview of a share link shows the same card for every link: not the name of what it opens, and a preview does not count as a use.
- Search engines get a title, a description and a canonical address for each public page, `/sitemap.xml`, and microdata. Your own pages and share links ask not to be listed.
- The first page says what kunai is, below the field, in a browser without a key.
- **For agents:** `/llms.txt`, and the guides as markdown (`/about.md`). A client that accepts `text/markdown`, as fetch tools of agents do, gets the exact text of a link and not a page. robots.txt lets assistants open a link that a person gave them.

### Forks, sources and agents

- **`kunai fork <link>`** makes a pin of your own from a share link: a text, a folder, or a repository with the same commit IDs. The link has to allow it: `kunai share --allow-fork`. That is a permission, not a barrier: whoever can read can copy.
- A fork says where it is from to everybody who can read it, in every version. `kunai verify` and `kunai proof` show it. The instance does not see it.
- Plans can cap a fork's size: `fork_size`.
- `kunai publish --source <pin or link>` names what a version was made with, encrypted. `kunai publish --after` names a recent Bitcoin block: not made before it.
- **`kunai key agent <name> <file>`** makes a seed for one agent from yours. `kunai pins --agent <name>`, and `--agent` with any command, opens its pins. It cannot be taken back for pins the agent already made.
- Timestamps' proofs travel with the pin. Whoever has a link gets the proof of the version it shows.
- `kunai mcp` has `fork`.
- **A pin that an agent makes is kept.** A seed from `kunai key agent` links its new pins to an account of its own; `--account=false` does not. Every publish says on one line whether the pin will be kept and how to keep it.
- A link given as an argument still works, and the command says once how to keep it off the command line. After a new link is made, the last line says to pass it on.
- `kunai fork` of a link that does not allow it makes no key on a new machine.
- Fixed: a pin whose signed head was larger than 64 KiB, which takes some hundred branches and tags, could be written and then not read.

### For agents

- **A share link can be followed.** Its answers have an `ETag`: `If-None-Match` answers 304 without opening anything. `Prefer: wait=30` with it, or
  the address `<link>/after/<number>` alone, holds the request until there is a new version. `HEAD` works.
- `<link>/about` says what a link is, as JSON. `/agents.txt` on every instance says how to use one, and every answer to a link points there. `/agents/skill.md` is a skill file for coding agents.
- **`kunai wait <link>`** waits for the next version, checked on your machine and without giving the instance the link; `--exec` runs a command for each.
- **`kunai mcp`** gives an agent kunai's commands as tools over MCP: [docs/agents.md](docs/agents.md).
- **Errors have changed form:** under `/s/` and `/api/` they are a line of text, `code: sentence`, and JSON only with `Accept: application/json`. Installed CLIs and git helpers get JSON as before; scripts of your own have to ask. All codes are in SPEC.md.
- Several `kunai` that start at once on a new machine make one key between them.

- **A link need not be an argument,** where other users of the machine can see it: `-` reads it from standard input, and `KUNAI_LINK` holds it. `kunai mcp` passes links on that way.
- `kunai mcp` has `stamp`, `proof` and `compare`.

### For people who publish

- **The app no longer flickers.** Your own pins, lists and account open in their own shape at once, and never first as a stranger's page. Nothing jumps while a page loads.
- What opens, arrives or leaves moves briefly and quietly, and not at all if your system asks for reduced motion.
- **Timestamps.** `kunai stamp` has a version's hash put into the Bitcoin chain through public OpenTimestamps calendars, and `kunai proof` checks by when the version existed, without trusting the instance. `kunai share` stamps what it shares, and the app shows it under Details. The calendars, which are other parties, get one hash.
- `kunai compare` says of two links which has the earlier block and whether their content is the same; `kunai verify` prints the content ID and the timestamp too.
- `kunai unshare <link>` works with the link alone.
- **A pin is a whole git repository:** any number of branches and tags, merges, submodules, notes and other refs. `git push` of an existing repository sends
  all of its history, and `git clone --depth` works. The names of branches and tags are sealed like everything else.
- Pins from before are repositories with one branch, `main`. Nothing has to be done, and links go on working.
- A share link can follow a branch or a tag, or show one version: `kunai share --branch`, `--tag`, `--version`. `get`, `verify` and the lists take the same.
- `kunai branches`, `kunai tags`, and `kunai prune`, which alone removes versions that no branch leads to.
- The app switches between branches and tags, shows merges in the history, and compares two of them.
- `kunai pins --rebuild` takes seconds for thousands of pins, not minutes; and the app's own files arrive compressed.
- [docs/mirroring.md](docs/mirroring.md): keep a pin in step with a GitHub repository.
- The CLI and the git helper come as binaries for Linux (static, x86_64 and
  arm64) and macOS: `scripts/install.sh`.
- The CLI says that it waits when a server limits it, and for how long, and
  gives up after a bounded time.
- A pin that is in no account and that nobody opened through a link may be
  removed after a time the instance sets. The app and the CLI say so when
  you publish.
- A pin that the instance removed says so at its address, to its owner too.
- Long histories clone and fetch several times faster over a slow connection, and a first push of one seals its files on all cores.
- The app's page loads the WebAssembly module when something needs it.
- `kunai links | head` and the like end quietly.
- Content is compressed before it is encrypted: histories of source code take about a third of the space. `kunai publish --no-compress` and
  `kunai compression <pin> off` turn it off for a pin.
- An insertion into a large file uploads the part around it, not all that comes after it.
- `kunai get` and git ask for many small blocks in one request, which is faster far from the server. The app's pages ask for their scripts at once and get them compressed: the start page is ready in half the time.
- `kunai check-app <instance>` says whether an instance serves exactly a signed release of the app, and which one. The app shows its build under "More".
- Releases are signed. The installer checks the signature and installs nothing without it.
- **A recovery phrase:** your key as 24 words to write on paper. The app offers it at the first pin, the CLI with `kunai key new` (or `kunai key phrase` for a key you have). `kunai key restore` and the app's sign-in take it.
- Several passkeys for one key. The account page lists them, removes one, also a lost one from another device, and says how many ways lead back into the account.
- The key in your browser is sealed under a key that the browser does not hand out.
- The CLI's configuration directory and its files are readable by you alone; existing ones are put right.
- The app has one sidebar, a search box over the page (Ctrl K), and one Details
  button for versions, share links and Unpin.
- Files and folders can be dropped on the page as soon as it shows; reading
  them shows its progress and can be cancelled.

### For people who run an instance

- **The server now makes requests to other hosts,** to four public OpenTimestamps calendars and two block explorers, when an owner has a version stamped. `KUNAI_CALENDARS=off` turns it off. The settings are in [docs/self-hosting.md](docs/self-hosting.md).
- **Upgrade the server before the clients.** Once a pin has a head of schema 3, older clients cannot push to it.
- **Requests may be held for up to 50 seconds.** A proxy in front must not give up on them sooner, or set `KUNAI_WAIT_MAX` lower; 0 turns it off. `KUNAI_WAITS_PER_LINK`, `KUNAI_WAITS_PER_IP` and `KUNAI_WAITS` cap them, and `kunai_waits` counts them.
- Plans have `names_per_pin` and `versions_per_pin`.
- New headers: HSTS when the public address is https, `Permissions-Policy`, `Cross-Origin-Resource-Policy`, `Integrity-Policy`, Trusted Types. A `robots.txt`. Request headers over 16 KiB answer 431.
- A "disk full" refusal counts what the server can really use; a block store that is not there answers 503, not 404.
- IPFS is told of the versions that branches and tags point at, and no longer of every version.
- **Before you upgrade:** back up, then read `docs/runbook-upgrade.md`. The index and the
  block store are brought to their new versions when the server starts.
- **Behind a proxy:** a client's address is taken from a header only from
  the proxies in `KUNAI_TRUSTED_PROXIES`. The default trusts none, so set it.
- `scripts/local.sh` runs the whole site on your own computer, with its own IPFS node.
- `/healthz` tells the public whether the instance is up and accepts pins. The detail,
  and `/metrics` for Prometheus, are at `KUNAI_OPERATOR_BIND`.
- `KUNAI_LOG_FORMAT=json`. No format logs an address, a token, or a path.
- `kunai-server check` looks at the whole configuration; `serve` refuses a wrong one.
- **Losing the disk loses seconds, not a day**, with Litestream beside the server (the compose profile `replica`): `docs/self-hosting.md`. The nightly backup stays as it is.
- A block store that hangs is given up on after `KUNAI_STORE_TIMEOUT_SECS` (10), and requests fail at once with 503 until it is back.
- `docs/durability.md` says what a power cut can lose. Four missing flushes were added.
- **A canary** (`KUNAI_CANARY_SECS`, off): the server publishes, reads, re-keys and unpins a pin of its own and says in its metrics whether that worked. Each hour a sample of the index is compared with the store.
- `deploy/alerts.yml` has alert rules for Prometheus.
- `KUNAI_WORK_BITS` (off) asks for a little computing before a pin without an account is taken, against a flood from many addresses. The CLI and the app do it by themselves; older ones cannot.
- **Small blocks share objects in a bucket** (`KUNAI_PACKS`, on for S3 unless the bucket itself is the block address): fewer and faster writes. What is removed is out of them within the hour. `docs/self-hosting.md`.
- Writes that arrive together share a transaction and a flush: more publishes a second, and unpins that wait less on a busy server, with the same promise of what is on the disk (`docs/durability.md`).
- Limits for pins without an account, reports of share links, and the
  commands `remove`, `removals`, `report`, `block`, `unblock`, `blocked` and `owned`.
- `scripts/backup.sh` and `scripts/restore.sh`, and `kunai-server fsck`.
- Purges that fail wait in a queue and are sent again.
