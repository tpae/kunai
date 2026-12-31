# Kunai on your computer

Install one small tool. Then pin files, folders and whole repos from your terminal, and clone them with git.

## 1. Install

One command. It also teaches git to open share links. It fetches the newest release for Linux or macOS, checks it, and puts two programs into `~/.local/bin`.

```console
$ {{INSTALL}}
$ export KUNAI_INSTANCE={{URL}}
```

It refuses to install where no signed release is out yet. Then build it from source, with [Rust](https://rustup.rs):

```console
$ cargo install --git https://github.com/tpae/kunai kunai-cli --locked
```

## 2. Pin a file or a whole repo

Run it on a file, or inside any folder. It is encrypted on your computer first, and only you can open it. In a folder, `.env` files, dependencies and build output are left out.

```console
$ kunai publish notes.md
$ kunai publish .
```

## 3. Share it

Make a link for the whole pin, or for one file or folder in it. It ends after 7 days unless you say otherwise.

```console
$ kunai share <pin>
$ kunai share <pin> docs --expires 1h --label 'For Sam'
$ kunai links <pin>
$ kunai unshare <pin> <link>
```

Your pins are listed in an encrypted pin of your own, the same list as in the app:

```console
$ kunai pins
$ kunai pins --search notes
```

## 4. Clone it with git

Anyone with a share link of a folder can clone it.

```console
$ git clone kunai::<share link>
```

The link opens on your computer: git asks for the pin without showing us the link. Git keeps the address in the clone's `.git/config`, and nobody can push with it.

## 5. Push changes

Clone your own pin by its address, without a link. Your key opens it. Each commit you push becomes a new version of the pin.

```console
$ git clone {{CLONE}}/<pin>
$ git push origin main
```

A repository goes to a new pin with its whole history, all branches and tags:

```console
$ git remote add kunai $(kunai new)
$ git push kunai --all
$ git push kunai --tags
```

## 6. Give it to your agent

Claude Code, Codex and other clients can use Kunai as tools over MCP:

```console
$ claude mcp add kunai --env KUNAI_INSTANCE={{URL}} -- kunai mcp
$ codex mcp add kunai --env KUNAI_INSTANCE={{URL}} -- kunai mcp
```

An agent that can run commands can learn them from a [skill file]({{URL}}/agents/skill.md) instead.

## Good to know

- `kunai publish .` starts a fresh history. `git push` keeps the one you have
- A clone by share link has the one branch that the link follows
- Your key is made on your computer and is never sent to us. Your pins are encrypted with it. We can read one only while a share link for it exists, and only when that link is used
