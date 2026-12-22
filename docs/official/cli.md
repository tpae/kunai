# Kunai on your computer

Install one small tool. Then pin files, folders and whole repos from your terminal, and clone them with git.

## 1. Install

One command. It also teaches git to understand `kunai://` links. It builds from source, so it needs [Rust](https://rustup.rs) and a few minutes.

```console
$ {{INSTALL}}
$ export KUNAI_INSTANCE={{URL}}
```

## 2. Pin a file or a whole repo

Run it on a file, or inside any folder. You get a link back.

```console
$ kunai publish notes.md
$ kunai publish .
```

## 3. Clone it with git

Anyone with the link can clone. On a private pin, the key is the part after `#k=`.

```console
$ git clone '{{CLONE}}/<pin>#k=<key>'
```

Git writes that address, key included, into the clone's `.git/config`. To keep the key out of it, set `KUNAI_LINK_KEY=<key>` and leave the `#k=` part off.

## 4. Push changes

Work as usual. Each commit you push becomes a new version of the pin.

```console
$ git push origin main
```

## Good to know

- History starts fresh on Kunai. Your old git history stays where it was
- One branch for now: `main`. No merges or tags yet
- The key to a private pin is made on your computer and is not sent to the server
