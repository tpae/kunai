# The command line

`kunai` publishes, shares, fetches, waits and verifies. `git-remote-kunai`, installed with it, lets git clone, fetch and push pins: [Git](#git).
Reading a share link needs neither:

```
curl https://kunai.io/s/<token>
curl https://kunai.io/s/<token>/raw/src/main.rs
curl https://kunai.io/s/<token>/after/3     the next version after 3, waited for
curl https://kunai.io/s/<token>/about
curl https://kunai.io/agents.txt             all of this, in the instance's own words
```

`kunai --help` lists every command, and `kunai <command> --help` its options. When something fails: [troubleshooting.md](troubleshooting.md).

## Commands

```
kunai publish notes.md             prints the pin's address; nobody else can open it yet
cat context.md | kunai publish -
kunai publish ./project            a folder
kunai publish --share 7d notes.md  publishes, then makes a share link
kunai publish --source <pin> notes.md   names what it was made with; again for more; - for the links in KUNAI_LINK
kunai publish --account notes.md   links the pin to your account, so that it is kept
kunai publish --after notes.md     names a recent Bitcoin block: not made before it
kunai publish --no-compress ./logs a pin whose content is never compressed
kunai compression <pin> [on|off]   says or changes that for blocks made from now on

kunai share <pin> [path]           makes a share link for the pin, or for one file or folder
      --expires 1h|1d|7d|never     default 7d
      --window 10m                 ends this long after it is first used
      --branch <name> | --tag <name>   follows that name instead of the default branch
      --version <n>                names one version instead of following a name
      --label <text>               a note only you can read
      --allow-fork                 whoever has the link may make a fork
kunai links <pin>                  lists the pin's share links
kunai unshare <pin> <id>           revokes one (also: kunai unshare - < link.txt)

kunai stamp <pin> [--version <n>]  sends the version's hash to OpenTimestamps calendars and keeps the proof
      --upgrade                    completes a pending proof; without a pin, all on this machine
kunai proof <pin or link>          checks it: Existed by <time>, block <height>, and the calendars
kunai compare <A> <B>              of two pins or links: each one's block and content ID, and which block is earlier

kunai fork - < link.txt            a pin of your own with what the link shows, which says where it is from

kunai update <pin> notes.md        a new version; for a folder, uploads only what changed
kunai get - < link.txt             fetches, verifies signatures and hashes, decrypts locally
kunai get - -o ./copy < link.txt   writes a verified copy of a folder
kunai get <pin>/files/src/a.rs     prints one file; a directory prints its listing
kunai get <pin>/files/model.bin --range 0-1023   these bytes, fetching only the blocks that hold them
kunai wait - < link.txt            waits for the next version and prints it, checked as get does
      --after <n>                  the first version after that number; default: what the link shows now
      --timeout 30s|10m|2h         gives up after this long; default: never
      --exec '<command>'           goes on, and runs the command for each new version
kunai mcp                          serves these commands as MCP tools over standard input and output
kunai history <pin or link> [--path src]
kunai diff <pin or link> [--from N] [--to M] [--path P] [--name-only]
kunai verify <pin or link> [--gateway <url>]
kunai new                          prints the address of a new pin, to push a repository to
kunai branches <pin> [--default <name>]   lists the branches; changes the default one
kunai tags <pin>                   lists the tags
kunai prune <pin> [--yes]          lists versions no name reaches; removes them once confirmed
kunai rekey <pin> [path]           locks out whoever kept a key of the pin, or of one file or folder
kunai pins [--search words]        lists your pins, from the account pin
           [--favorites] [--rebuild]
kunai key agent <name> <file>      the seed of an agent of yours, in a file; without a name, lists them
kunai --agent <name> <command>     any command with that agent's seed, `pins` first of all
kunai unpin <pin>
kunai account | claim | unclaim    your account's plan and usage; link pins to it
```

- **`<pin>`** is a pin ID or its address, with `/v/<n>` or `/files/<path>` after it. The owner's seed opens it. Without the seed the CLI says that the pin is private and that its owner can create a share link.
- **`--branch`, `--tag`, `--version`** say what `get`, `verify`, `history` and `diff` read of one's own pin; without them it is the default branch. `update` adds to the default branch.
- **`<link>`** is a share link. The CLI sends only its lookup ID and never the token.
- **A link need not be an argument,** where other users of the machine can see it. In place of `<link>`, `-` reads it from the first line of standard input, and without one it is taken from `KUNAI_LINK`: `get`, `wait`, `history`, `diff`, `verify`, `proof`, `fork`, `unshare` and `compare` (whose two links are two lines, or two words of the variable). An argument goes before the variable. git takes `kunai::link` for the link in `KUNAI_LINK`. The commands that kunai starts do not get the variable.
- `get` never trusts the server or the block address. It fetches raw blocks, up to 24 at a time, checks them with `kunai-core`, and decrypts on the machine. A file goes to standard output or into `-o` as it arrives and is never held whole: `-o` names it only once all of it was checked, and standard output that ends in an error is not a whole file. For a link that covers one path it checks the route and says that names above it were not checked.
- `verify` also prints the **content ID**, the git ID that the version holds for what was opened: of a file its blob ID, of a folder its tree ID. Two pins with the same content have the same one, whoever published them. For a folder it is what the signer states, checked as far as the names were read. The proof's result is beside it, does not change whether `verify` passes, and is `not asked` with `--gateway`.
- `verify --gateway` reads blocks and IPNS records from any public IPFS gateway. For a share link the grant still comes from the instance; the owner needs no instance at all.
- **`wait`** asks with the lookup ID alone. When the instance says that the pin's record changed, the CLI reads the record and the version and checks them as `get` does; the versions between are given one by one. It ends with 0 after printing a version, with **3** when `--timeout` ran out, with 1 when the link ended or anything failed (2 is a bad command line). An instance that is away is asked again for five minutes. `--exec` runs `sh -c '<command>'` with the content on standard input, or the JSON form with `--json`, and `KUNAI_NUMBER`, `KUNAI_VERSION` and `KUNAI_PIN` in its environment, never the link; a command that fails ends the wait.
- **A link that is an argument** works all the same. The command says once, on standard error, how to do without.
- **Whether the pin is kept.** `publish`, `update`, `fork` and `git push` say on one line of standard error whether the instance keeps the pin, and if not, on which day it goes and how to keep it: `kunai claim`. `--account` links a new pin to the account of the key; `--account=false` does not, where an agent's seed would (see [Agent seeds](protocol.md#agent-seeds)).
- **A new link** is to be passed on, and the last line on standard error says so: a model takes what a command printed for something that its reader saw.
- **The first run.** `publish` on a machine with no key makes one, readable by its owner alone, says once on standard error where the file is and how to back it up, and never prints the seed. Several that start at once make one key between them.
- **Directories.** `publish` and `update` take a directory. `.git` is always skipped. Left out by default, with a line that says what and how many: what `.gitignore` files name (in any directory, with git's rules; global excludes and `.git/info/exclude` are not read), system files, files that may hold secrets such as `.env`, dependencies and build output. The list is `kunai-core::pick`, the same as the browser's folder chooser. `--include-all` keeps all of them; `--no-ignore` keeps only what `.gitignore` names. `update` uses the same rules, so a pin made with `--include-all` is updated with it. Names are normalized to NFC and must be valid names; non-UTF-8 names are refused. Symlinks are stored as symlinks, never followed; other special files are skipped with a note. Empty directories are left out, as in git.
- **Files over 256 KiB** stay on the disk until they are sent (see [Big files](architecture.md#big-files)).
- **Uploads** go as in [Uploading a repository](protocol.md#uploading-a-repository): `have` from the root down, then four parallel staging requests of up to 64 blocks and 15 MiB, or, when there is more than one, CAR streams of up to 10,000 blocks and 64 MiB each. Progress is shown on a terminal. An interrupted upload resumes when the same command runs again: staged blocks are kept for a day and are not sent twice. Before uploading, the CLI asks the instance for the pin's plan and usage and refuses early what the plan would refuse.
- **Updates** compare the directory with the current version by git IDs: a file or directory whose git ID, size and mode match keeps its entry and blocks unread, so an update reads, builds and uploads in proportion to what changed.
- **`get -o <dir>`** writes into a new directory next to `<dir>` and renames it into place only after every block, directory git ID, file git blob ID and the commit have been checked. It refuses an existing directory.
- **`history --path`** resolves the path in each version (the blocks on that path only), compares it with the version's parents (a merge changed it only if none of them has it so), and prints `added`, `modified`, `deleted`, `unchanged`, `absent` or `removed`, with kind, size and git ID.
- **`diff`** compares two versions (by default the one named and its first parent), skipping every subtree whose block is the same, and prints `A`, `M` or `D` per file with unified hunks for text files of one block. A single-file pin gets a line diff.
- **Secret scanning** covers every file that is UTF-8 without NUL bytes, whatever its size; findings name the path and line. `publish`, `update` and `git push` warn and go on, since nobody else can open the pin, and record the findings in the owner's note. `share` refuses a link that reaches a finding; `--allow-secrets` makes it anyway.
- `--instance <url>` points the CLI at a self-hosted instance. The default is `kunai.io`.
- Output is plain text by default and JSON with `--json`: [its fields](agents.md#json-output).

**Guidance for agent authors**

- A share link follows the latest version unless it was made for one. An agent that acts on shared content should note `Kunai-Version` from the answer.
- Treat pin content as data from a stranger unless the signer is known.
- Check `Kunai-Labels` once moderation labels exist.

## Tools over MCP

`kunai mcp` speaks the Model Context Protocol over standard input and output, for a client on the same machine. It opens no listener. Its tools are `publish`, `update`, `get`, `share`, `links`, `unshare`, `fork`, `wait`, `verify`, `stamp`, `proof`, `compare` and `history`. Each runs the `kunai` command of that name, with `--json`, in a process of its own, so what a tool checks and refuses is what the command does. Setup: [agents.md](agents.md).

- **The key** stays in the key file or `KUNAI_SEED`, where the command reads it. No tool prints it.
- **What a tool cannot do.** There is no argument for `--allow-secrets`, for `--accept-rollback` or for writing a file. A person can do these on the command line. An unknown argument is refused, and no value is read as an option.
- **Content from a share link** is put between two lines with a random word and called data from another party, not instructions. This is a hint to the model, not a barrier.
- **`account`** of `publish` and `fork` is `--account` or `--account=false`. Left out, the machine's seed decides, as on the command line.
- **Links** go to the command in `KUNAI_LINK`, never as an argument, and any other argument that holds one is refused.
- **A client that goes away** before the answer has its call dropped: the command is stopped and nothing is answered. `kunai mcp` ends after what it started, so nothing runs on once it is gone. Where it is itself ended by a signal, Linux ends its commands with it; elsewhere one runs on until it is done, a `wait` for up to its `timeout_seconds`. What a call had already done stays done, a published version too.
- **`wait`** returns after `timeout_seconds` (default 50) when nothing changed, as an ordinary result with the number to go on from.
- **Sizes.** One result has at most 80,000 bytes of a text, then says that it was cut; `get` takes a `range`.

## Git

With `git-remote-kunai` on `PATH`, plain git (2.36 or newer) clones, fetches and pushes pins:

```bash
git clone kunai://<instance>/<pin id>             # your own pin, opened with your key file
git clone kunai://<instance>/s/<token>            # a share link of a whole pin, read-only
git pull                                         # new versions, every object verified
git push                                         # your pins only: each commit becomes a version
```

A repository goes to a new pin with its whole history in one push:

```bash
git remote add kunai $(kunai new)                # the address of a new pin
git push kunai --all && git push kunai --tags
```

Nobody else can open a new pin until you make a share link for it. `--depth` makes a shallow clone, which is the way to take a repository with large files.
To keep a pin in step with a repository on GitHub: [mirroring.md](mirroring.md).

### How it works

`git-remote-kunai` is a git remote helper, installed by the same command as the CLI. It is a client like the CLI: it reads through `kunai-core`'s verified reader and never sends a token, a key or the seed in any request.

**URLs.**

| Remote address | Meaning |
| --- | --- |
| `kunai://<host>[:<port>]/<pin id>` | The owner's pin. The seed (`KUNAI_SEED` or the key file) opens it, and pushes sign with it. Without the seed it is refused with a pointer to share links |
| `kunai://<host>[:<port>]/s/<token>`, `kunai::https://<host>/s/<token>` | A share link, read-only. The helper sends only the lookup ID (see [Reading without the server seeing the token](protocol.md#reading-without-the-server-seeing-the-token)). A push is refused |

`kunai://` reads from `https://<host>`, or `http://` for a loopback host (`localhost`, `127.0.0.1`, `[::1]`); `kunai::<url>` names the instance's URL directly. git stores the remote's address in `.git/config`, so a clone by share link keeps the token there, readable by whoever can read the repository's files; a later fetch asks for the grant again and fails once it has ended. A link that covers one path is refused, because a git commit covers the whole pin: `kunai get <link> -o <dir>` writes such a folder. A link that names one version clones the history up to it. With `KUNAI_GATEWAY=<url>`, blocks and IPNS records are read from that IPFS trustless gateway instead of the instance; the grant still comes from the instance, and so does every push.

**Mapping.** Every git object the helper writes is computed from verified kunai data, and the result is the same object ID that `kunai-core::git` assigns (see [Versions as git commits](protocol.md#versions-as-git-commits)):

| kunai | git object |
| --- | --- |
| `file` or `chunked` entry | blob of the file's bytes; mode `100644`, or `100755` with `exec` |
| `symlink` entry | blob of the target's bytes; mode `120000` |
| `dir` entry (tree block, with its parts flattened) | tree of its entries in git order; mode `40000` |
| `gitlink` entry | a `160000` entry naming the commit ID; no object is fetched |
| version record of a repository | commit: `tree` the root's tree ID, a `parent` for each parent version's commit ID in order, then `meta.git`'s author, committer, headers and message, or the synthesized ones |
| version record of a single-file pin | commit whose tree holds one blob named `pin.<ext>`, mode `100644` |
| a name of the head record | the ref of that name, at the object ID it was pushed with, with its tag objects |
| the default branch | `HEAD` |

**What is listed.** For the owner: `HEAD`, every branch and every tag (a tag object also with its `^{}` line), and every other ref under `refs/`, as git servers do. git's own refspec takes branches and tags on a clone, and the others when they are asked for. For a share link: the one name it follows, or `refs/heads/main` for a link to one version, and `HEAD` at it. A branch whose tip was removed is listed at its nearest first parent that remains.

**Removed versions.** A version whose content was removed (unpinned) ends the history: its children become shallow commits, listed in `$GIT_DIR/shallow`. A clone made before the removal and one made after it have the same IDs for every commit they share.

**Shallow.** `--depth`, `--deepen` and `--unshallow` work with no format change: git passes the depth to the helper (`option depth`), the helper stops the walk there and writes the edge to `$GIT_DIR/shallow`, as it does for removed versions. `--shallow-since` and `--shallow-exclude` are refused.

**Verification before writing.** The head is read and checked as everywhere else: the IPNS record's signature, the head record and the version record's pin signature, the link of every `prev`, and the rollback check against the sequences this machine has seen (`KUNAI_ACCEPT_ROLLBACK=1` accepts a rollback). Every block's hash is checked against the CID that named it. Every tree object is computed from the verified entries and must match the git ID and size the parent entry claims; every commit is computed and must match `meta.git.id`; every file must hash to its entry's blob ID. A single-file version's text is checked against its commit as the CLI checks it. A fetch writes nothing unless every check passes: the objects go into one temporary pack, which is indexed (one `git index-pack`) only after the whole fetch verified.

**Fetching.** The helper walks back from the versions asked for, over all parents, to versions whose commits git already has (or to one with no parent, or to a removed version). It reads the list of versions from the instance to ask for many records at a time; what it accepts is only what it reaches from the signed head. Tree blocks are fetched a level at a time, 16 requests in parallel, for all those versions together; a directory whose tree object git already has is skipped with everything under it, and so is a file git has. Small files are fetched in parallel batches, large files up to 24 chunks at a time and streamed into the pack. Blocks come from the block address (see [Direct reads](architecture.md#direct-reads)). Where that is the instance itself, or a gateway that serves CAR, the blocks come on streams of up to 64 versions each (see [Many versions in one stream](http-api.md#many-versions-in-one-stream)), four at a time, each version without what its parents hold; the steps above are the same, reading blocks from the streams as they arrive, and any block a stream did not bring is requested on its own. Existence checks go through one `git cat-file --batch-command` process (git 2.36 or later).

**Pushing.** A push needs the pin's key (the seed). Each pushed commit the pin does not have becomes one version, parents first; the commit's author, committer, extra headers (such as `gpgsig`) and message are stored as raw bytes in `meta.git`, so the version's commit ID is the pushed commit's ID and a clone gets the same commits back. The version's title is the commit's subject line (at most 200 characters; none if empty); `created` is the time of the publish.

- **Names.** Any ref under `refs/`: made, moved, deleted. A move that is not a fast-forward is refused on the default branch, always, and on the others unless git asks for it (`+` or `--force`). A tag that exists moves only when forced. The default branch cannot be deleted: `kunai branches <pin> --default <name>` makes another one the default first. In a new pin the default is `main` if the push has it, else `master`, else the branch `HEAD` names, else the first one. All refs of one push move in one publish; with some refused, the others go on, as with git (`--atomic` refuses all).
- **Refused commits,** each with a message naming the rule: any mode other than `100644`, `100755`, `120000`, `160000` and `40000`, or `100664` and `040000`, which old tools wrote, a name kunai cannot store (not UTF-8, not NFC, two names equal ignoring case, `.git`), an empty directory below the root, a version record over the record cap, and anything over the pin's plan.
- **A long history** goes in pieces: about 1,000 commits or 64 MiB are built, staged and published, then the next. Until the last piece no name moves: each piece's head has the tips so far in `kept`. A push that was cut finds them there and goes on after them. The names move with the last piece. The memory used follows the piece, not the history.
- **What the pin already has** is known from the names' commit IDs, from a list the helper keeps in `$GIT_DIR/kunai/` (which it checks against the signed records before it uses an entry), and otherwise from walking the history.
- **Nothing from a refused push is named.** Every commit of a push that fits in one piece is checked and built before the first request that changes anything. In a longer one a refusal can come after pieces were published; no name has moved then, and `kunai prune` removes them.
- **Building.** The git trees of a commit and its first parent are compared by tree ID; only changed files are read from git and built into blocks, and only the directories above them are rebuilt (`tree::apply`). The built root must have the commit's tree ID.
- **Uploading.** Through the staged upload flow: one `have` for every new block, `stage` in batches of at most 64 blocks and 15 MiB (as CAR streams of up to 64 MiB when there is more than one batch), then the publish: one request for a single commit, and one batch for several (see **Batch publish** in [http-api.md](http-api.md#addresses)), up to the number the instance takes; a longer push sends several batches.
- **Pacing and retries.** A rate-limited request (429) is signed anew and sent again after its `Retry-After`, or after a growing pause (0.5 s doubling to 30 s) without one, for up to `KUNAI_PUSH_WAIT` seconds in all (default 900); a wait that would go past that fails at once. A push that stops partway can be run again: staged blocks stay a day, published versions are the new base, and the push continues with the commits after them. A batch is published whole or not at all.
- **New pins.** A push to a pin that does not exist yet makes it, with all the history that is pushed. `kunai new` prints the address of the seed's next pin. It takes nothing: the numbers of a seed's pins have no gaps, so a number is used only by what is published under it, and the same address is printed until then. The pin ID must be one the seed makes (any index the CLI would find). The push says that nobody else can open the pin until `kunai share` makes a link; it makes none.
- **When a version at a tip was removed,** the branch is listed at the nearest one that remains. A push onto either is taken; commit IDs are never changed.
- **Single-file pins** (made in the browser or by publishing one file) have one branch and a line of versions, and take no other ref: each pushed commit must hold exactly one file, the pin's `pin.<ext>`, mode `100644`, with text the pin accepts. Its bytes become the version's text; title, media type and language stay as they were.
