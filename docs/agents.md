# Kunai for agents

Three ways, from the least to the most. Each works without the others.

| | Needs | Who can read the content |
| --- | --- | --- |
| [Plain HTTP](#plain-http) | A fetch tool | The instance, while it answers |
| [The command line](#the-command-line) | The `kunai` binary | Your machine alone |
| [Tools over MCP](#tools-over-mcp) | The same binary, and a client that speaks MCP | Your machine alone |

`scripts/agents-test.sh` runs every command on this page, against an instance
of its own and with the two clients named here.

## Plain HTTP

An agent that is given a share link needs nothing else. Every answer to a link
points to `/agents.txt` on its instance, which says how to read a link, check
it for a change, wait for the next version and install the CLI:

```bash
curl -s https://kunai.io/agents.txt
```

## The command line

Install `kunai` as the [README](../README.md#install) says. The first
`kunai publish` makes a key on the machine, says where the file is, and works
from then on. Set the instance once if it is not `https://kunai.io`:

```bash
export KUNAI_INSTANCE=https://kunai.io
```

Publish something, and make a link for whoever should read it:

```bash
echo "first draft" | kunai publish --share 1d -
```

A coding agent that can run commands learns the rest from the
[skill file](agents/SKILL.md). Each instance serves it too. For Claude Code, in
your home directory for all projects, or in a project's `.claude/skills`:

```bash
mkdir -p ~/.claude/skills/kunai
curl -s https://kunai.io/agents/skill.md -o ~/.claude/skills/kunai/SKILL.md
```

For agents that read `AGENTS.md`, [this repository's](../AGENTS.md) has a short
section to copy.

## A key for each agent

An agent that has your key file owns all your pins. Give it a seed of its own,
made from yours by a name:

```bash
kunai key agent reviewer ./reviewer.seed
```

Put that file, or its content in `KUNAI_SEED`, where the agent runs, and not your
own key. The agent then has pins and an account like any user. You see and open them
with your key:

```bash
kunai pins --agent reviewer
```

`--agent reviewer` works with every command. **What you gave cannot be taken back**
for pins the agent already made: you can re-key them and stop handing the seed out.
The instance is not told that the agent is yours.

## What is kept

An instance removes a pin that is linked to no account when nobody opens it through
a share link for some time (90 days on kunai.io; [plans.md](plans.md)).

| Who publishes | With nothing said | Otherwise |
| --- | --- | --- |
| A key that the machine made itself, yours or an agent's | Not linked: the pin goes on the day that is printed | `--account` links it, `kunai claim <pin>` later |
| An agent's seed from `kunai key agent` | Linked to an account of the agent's own: the pin is kept | `--account=false` does not link it |

It is the same for `kunai publish`, `kunai fork`, a first `git push` and the tools.
Every publish says on one line whether the pin will be kept, and how to keep it when
not. `kunai pins --agent <name>` shows the agent's pins to you, linked or not. Pins of
one account are known to the instance as belonging together. The seed says that it is an
agent's by `#agent` at its end; one that was made before this was so does not, and
an agent with such a seed needs `--account`.

## Work on what somebody sent

A share link is read-only. `kunai fork - < link.txt` makes a pin of your own from it, if
the link was made with `kunai share --allow-fork`. The fork says where it is from to
whoever reads it. That permission is no barrier: whoever can read can copy. In git a
fork is another remote: fetch from the link, merge, push to the fork. To name what
a new text was made with, without copying it: `kunai publish --source -`, with the link in `KUNAI_LINK`.

## Tools over MCP

`kunai mcp` is an MCP server over standard input and output. The client starts
it; it opens no port and no window. Its tools are `publish`, `update`, `get`,
`share`, `links`, `unshare`, `fork`, `wait`, `verify`, `stamp`, `proof`, `compare`
and `history`, each the command of that name.

### Claude Code

For you, in the project you are in:

```bash
claude mcp add kunai --env KUNAI_INSTANCE=https://kunai.io -- kunai mcp
```

Check that it connects:

```bash
claude mcp list
```

For everybody who works on a project, add `--scope project`, or put this in
`.mcp.json` at its root:

```json
{
  "mcpServers": {
    "kunai": {
      "type": "stdio",
      "command": "kunai",
      "args": ["mcp"],
      "env": { "KUNAI_INSTANCE": "https://kunai.io" }
    }
  }
}
```

### Codex

```bash
codex mcp add kunai --env KUNAI_INSTANCE=https://kunai.io -- kunai mcp
```

```bash
codex mcp list
```

That writes this to `~/.codex/config.toml`:

```toml
[mcp_servers.kunai]
command = "kunai"
args = ["mcp"]

[mcp_servers.kunai.env]
KUNAI_INSTANCE = "https://kunai.io"
```

### Any other client

Have it start the command `kunai` with the argument `mcp`. If it does not find
`kunai`, give the full path that this prints:

```bash
command -v kunai
```

## What to know

- **The key** is in the key file (`kunai key path`) or in `KUNAI_SEED`. No tool
  shows it. An agent that can run commands or read your files can read it all
  the same: the key file is protected from other users of the machine, not from
  programs that run as you.
- **Your say.** Reading tools are marked as such and `unshare` as one that
  takes away, so that a client can ask you before the others. Keep it asking for
  `publish`, `update`, `fork` and `share`: `publish` with a path reads that file or
  folder, and `share` gives it to whoever has the link.
- **Possible secrets.** A link to a pin in which `kunai` found one is refused.
  You can allow it on the command line, with `--allow-secrets`; a tool cannot.
- **What others wrote** comes back between two marked lines, with a note that it
  is data and not instructions. A model may follow it all the same: do not let an
  agent act on a stranger's link without a look.
- **Waiting.** `wait` answers after 50 seconds if nothing changed, and the agent
  asks again. A client that stops a tool sooner needs a smaller
  `timeout_seconds`.
- **A call that is given up.** If the client goes away before a tool has answered,
  the call is dropped: the command is stopped, before `kunai mcp` itself ends, and
  its answer is lost. What it had
  done by then stays, so a `publish` may have made a pin that nobody was told of;
  `kunai pins` lists it. A client that starts again has to call again.
- **On a shared machine** others can see the command line of a program while it
  runs. `kunai mcp` puts no link there. On the command line you need not either:
  `kunai get - < link.txt` reads the link from standard input, and every command
  that takes a link takes it from `KUNAI_LINK` when there is no argument. A link that
  is an argument works, and the command says this once.
- **Timestamps.** `share` and `stamp` send one hash to public OpenTimestamps
  calendars, and `proof` asks two public block explorers for a block header. Set
  `KUNAI_CALENDARS=off` to send none.

### JSON output

`--json` prints one JSON value on standard output and nothing else there; what is said to people stays on standard error. These fields are stable. More may be added.

| Command | Fields |
| --- | --- |
| `publish`, `update` | `pin`, `n` (the version's number), `version` (CID), `content` (CID), `address`, `permanent` (the version's own address), `removed_after` (Unix seconds or null). `publish --share` adds `share`, as `kunai share` prints it. `fork` prints the same, with `forked_from`: `pin`, `version`. Folders add `sent` and `summary` |
| `share` | `link`, `id`, `short`, `path` (empty for the whole pin), `expires` and `window` (or null) |
| `links` | `links`, a list of `id`, `short`, `path`, `follows`, `version`, `label`, `fork`, `created`, `expires`, `window`, `first_used`, `last_used`, `ends`; and `limit` |
| `unshare` | `revoked` (the ID) |
| `get` of a text | `pin`, `n`, `latest`, `version`, `content`, `signer`, `title`, `mime`, `lang`, `created`, `permalink`, `text` |
| `get` of a file in a folder | `path`, `kind`, `size`, `text` (null when it is not text of one block) |
| `get` of a folder | A list of `name`, `kind`, `size`, `cid` |
| `wait` | `changed` (true), `pin`, `n`, `latest`, `version`, `created`, `kind` (`text`, `file`, `dir`), `path`, and `size` and `text`, or `entries` as for a folder. When the time ran out: `changed` (false) and `n` |
| `history` | A list, newest first, of `n`, `version`, `content`, `created`, `title`, `available`. With `--path`: `n`, `version`, `created`, `change`, `kind`, `size`, `git` |
| `verify` | `source`, `pin`, `signer`, `version`, `n`, `latest`, `content`, `checked`, `history`, `content_id` (`id`, `kind`: `blob` or `tree`, `read`: whether kunai computed it from the content itself), `proof` (the fields of `proof` from `state` on), `after`, `forked_from` and `named_sources` as for `proof` |
| `stamp` | `pin`, `n`, `version`, `state` (`pending` or `complete`), `block`, `time`, `existed_by` (or null), `calendars`, `sent` (whether calendars were asked to stamp it now), `failed` (a list of `calendar` and `why`), `file`, `uploaded`, `warnings`. `stamp --upgrade` without a pin: `proofs`, a list of these |
| `proof` | `pin`, `n`, `version`, `author_says`, `state` (`complete` or `pending`), `block`, `block_hash`, `time` (Unix seconds), `existed_by`, `calendars`, `sources` (of the block's header), and `error` and `message` (null). `after` (null, or `block`, `block_hash`, `time`, `not_before`, `sources`, `error`, `message`), `forked_from` (null, or one of the following) and `named_sources`: a list of `pin`, `version`, `content`, `signed` (null when the record is not there), `author_says`, `proof`. When a check fails: `error` (the code) and `message`, and the exit code is 1 |
| `compare` | `a` and `b`, each with the fields of `proof` and `content` (as `content_id` above); `earlier` (`a`, `b`, `tie`, or null when a completed proof is missing), `same_content`, `says`. `state` may be `none` or `failed` here; with a failed one the exit code is 1 |
| `key agent` | `agent`, `file`, and `seed` only with `--print`. Without a name, a list of `agent`, `since` |
| `pins` | A list of `pin`, `kind`, `n`, `size`, `updated`, `name`, `favorite` and more |
