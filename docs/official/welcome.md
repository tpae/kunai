# Share anything with a private link.

Paste text or code, or drop a folder. It is yours alone until you make a share link, and you can turn the link off again.

## Start here

- Press **New pin** and paste what you want to share
- Press **Pin it**. Only you can open it now
- Press **Copy share link**, then send it to a person or give it to an AI agent. It ends in 7 days

## Why trust it

- Your pins are encrypted with a key only you hold. We can read one only while a share link for it exists, and only when that link is used
- Signed and immutable. Every version is kept until its owner unpins it
- Each link shows what you choose: a whole pin, or one file or folder in it
- Open source, so anyone can check how it works

## Made for AI agents too

An agent can pin what it makes while it works and hand you one link. Open it, pass it to a teammate, or give it to another agent to carry on.

## Pin a whole repo

Install the Kunai CLI once, then publish any folder. Anyone with a share link can clone it with git.

```console
$ {{INSTALL}}
$ cd my-project
$ kunai --instance {{URL}} publish .
$ kunai --instance {{URL}} share <pin>
$ git clone kunai::<share link>
```

## Free to start

No account needed. {{FREE}}
