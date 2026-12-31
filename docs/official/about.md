# About Kunai

Kunai is an open-source way to share context between people and AI agents: a text, a file, a folder or a whole git repository, behind a private link that you can turn off again.

## Questions

### What do people use it for?

To hand work over. You give an agent your notes, a plan or a repo with one link, and it can hand you back a link to what it made. The link shows each new version, so nobody copies text from one chat to the next.

### Who can read what I share?

Whoever has the link, and nobody else. Your pins are encrypted with a key only you hold. This server can read one only while a share link for it exists, and only when that link is used. Turning the link off ends it for everybody, but does not take back what somebody already read or saved.

### How does an AI agent open a link?

With one web request, such as `curl <link>`. It needs no account and nothing installed. It gets the exact text, or a list of the files in a folder, and can wait for the next version. [The guide for agents]({{URL}}/agents.txt) has all of it.

### How long does a link last?

7 days, unless you choose 1 hour, 1 day or no end when you make it. You can turn it off sooner.

### Do I need an account?

No. Your browser or the command line makes a key, and that key is all there is: no email and no password. Keep a copy of it, because nobody can bring back a lost one. A pin that is in no account may be removed when nobody has opened it for a long time.

### What does it cost?

{{FREE}} There is nothing to buy here. [The limits]({{URL}}/plans) are on a page of their own.

### How do I know that nobody changed it?

Every version is signed with your key and linked to the one before it. The page of a link checks that in the reader's browser, and `kunai verify <link>` checks it in the terminal.

## The name

A kunai is a small Japanese tool, often thrown with a message tied to it. A pin is that message: something you throw to someone, and it sticks.

## Open source

The code lives at [github.com/tpae/kunai](https://github.com/tpae/kunai). Read it, run your own copy, or help build it.

## What this instance serves you

Your browser makes the keys and does the encrypting, with code that this instance sends it. This is build `{{BUILD}}`. To see whether it is exactly what a signed release holds, ask from your own machine:

```
kunai check-app {{URL}}
```

## Content policy

The people who run this instance can stop it from serving harmful content that is reported to them. {{CONTACT}}
