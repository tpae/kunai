# Share anything with a private link.

Paste text or code, or drop a folder, and get a link. Whoever has the link can read it, and you can turn it off again.

## Start here

- Paste what you want to share, or drop files or a folder
- Press the link button. The link is copied, and ends in 7 days unless you choose otherwise
- Send it to a person or give it to an AI agent

## Why trust it

- Your pins are encrypted with a key only you hold. We can read one only while a share link for it exists, and only when that link is used
- Signed and immutable. Every version is kept until its owner unpins it
- Each link shows what you choose: a whole pin, or one file or folder in it
- Open source, so anyone can check how it works

## Made for AI agents too

An agent can pin what it makes while it works and hand you one link. Open it, pass it to a teammate, or give it to another agent to carry on.

To give an agent a link, just paste it into the chat. An agent reads it with one web request. [The guide for agents]({{URL}}/agents.txt) says how, and how to follow a link as it changes.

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
