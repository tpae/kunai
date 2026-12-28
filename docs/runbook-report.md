# Runbook: handle a report

You cannot read pins. You can read what a reported link opens, because the person who
reported it gave you the link.

1. `kunai-server report list`. The metric `kunai_queue_depth{queue="reports"}` says when to look.
2. **Before you open it, think of what it may be.** For what may be child sexual abuse
   material, do not open it, copy it or save it: possession is a crime in most places, and there
   are duties to report it and to keep evidence, which differ. Get a lawyer's answer
   for your country before you need it. Then go to step 4.
3. `kunai-server report open <n>` prints the pin, the version, the account if it is
   claimed, and the text or the list of files. `--to <new dir>` saves the files: only on
   a machine where opening them does no harm.
4. Decide:

   | It is | Do |
   | --- | --- |
   | Nothing wrong | `report close <n>` |
   | One bad pin | [Remove it](runbook-removal.md) |
   | Malware, phishing, spam in numbers | `owned <pin>` for the rest of the account. `block <account> --reason "…"`, then remove each. A pin in no account shows only itself |
   | About a crime, or a letter from an authority | Keep the output of step 3 and `removals` if you may; get advice; then remove |

5. `report close <n>` erases the link, and with it your access. Do it soon: until then the
   link's token is on your disk ([threat-model.md](threat-model.md)).

## A copy of something you took down

Whoever has a link can copy what it opens. `kunai fork` makes such a copy with the leave of the link, and
anybody can make one without it by reading and publishing. Either way **the copy is a pin of its own**: another
key, other blocks under other hashes, and where it is from is sealed. So:

| You can | You cannot |
| --- | --- |
| Remove each copy that somebody reports, with the link they give you | Find the copies of a pin, or ask kunai whether there are any |
| See with `owned <pin>` what else the same account claimed, and block the account | Tell from a pin on your instance that it is a fork, or of what |
| Read "Forked from" in what a reported link shows. It is the word of whoever made the copy: it may be missing or false | Reach a copy on another instance, on an IPFS node, or on somebody's disk |
| Stop the *same* sealed block from coming back (`deny`) | Stop the same text from coming back in another pin: it is another block |

Taking down one pin does not touch its forks, and taking down a fork does not touch its origin. **Each needs its
own report.** Treat each on its own: the origin may be fine and the copy not, or the other way round.

What to answer somebody who writes that a copy is still there:

> Thank you. We removed the pin you reported on <date>. What you found now is a separate pin. Everything here is
> encrypted with keys that we do not have, so we cannot search for copies or tell which pins are copies of others.
> Please send us the link of each copy that you know of, or use "Report" on its page, and we will look at each. We
> cannot remove copies that are kept somewhere else.

For somebody whose own text was copied: the date in a pin is what its author says. A
[timestamp](../SPEC.md#timestamps) shows which of two pins can prove the earlier date, not who wrote the text. That
is for them to settle, or a court; you decide only what stays on your instance.

## Who answers

Reports are anonymous: there is nobody to answer. Someone who wants an answer writes to
`KUNAI_CONTACT_EMAIL`.
