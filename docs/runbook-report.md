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

Reports are anonymous: there is nobody to answer. Someone who wants an answer writes to
`KUNAI_CONTACT_EMAIL`.
