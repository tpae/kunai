# Runbook: a leaked operator key

An instance has no master key: nothing you hold opens a pin. But these are your powers,
and whoever has one has it too. Find the one that leaked, close it, then look at what it could do.

| Leaked | What it can do | Close it |
| --- | --- | --- |
| **A shell on the box**, or Docker access | Everything | [Server compromise](runbook-compromise.md), not this page |
| **The repository, its releases or a CI token** | Put code on the machine of everybody who installs or updates the CLI, and on your server at the next build | Revoke it. Take the releases down until you have compared them with a build of your own (`scripts/release-build.sh`), tell people, and treat machines that installed in between as compromised |
| **DNS or the domain's account, or a TLS key** | Be your instance: serve other code to browsers, and take seeds | Take the account back, revoke the certificate, look at Certificate Transparency for others. Then [server compromise](runbook-compromise.md) from step 4 for the time it was open |
| **The CDN's account** (not only the purge token) | The same, if it terminates TLS | The same |
| `KUNAI_CF_TOKEN` | Purge the cache, if it was made for that alone. A token with more rights is the line above | Make a new one with *Cache Purge* on one zone. Restart kunai |
| **The block store's key** | Read ciphertext (public anyway), and **delete or replace blocks**. A replaced block is refused by every client | New key, restart, `fsck --read`, and restore what is missing |
| **The backup's key** | Read the index: pins, sizes, times, claims, sealed keychains. Delete backups | New key, look for deletions, make a full backup in a new place |
| **The operator's address** was reachable | See health and metrics: how busy you are. It changes nothing and names no pin | Close the port. Nothing to rotate |
| **The seed of the official pins** | Publish new versions of your guides, under your badge | Take them out of `KUNAI_OFFICIAL` and restart, `remove` them, make a new seed, and run `scripts/official-pins.sh` |

Afterwards: read `kunai-server removals`, `denylist`, `blocked` and `plan list` for things you
did not do. The log of removals is a table in the database: someone who could write to the disk could
change it, so compare it with the copy next to your backups.
