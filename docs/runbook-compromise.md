# Runbook: the server was compromised

Somebody ran code as kunai-server or root, or changed what visitors were sent. What that
gives them is in the [threat model](threat-model.md#a-compromised-server). In short: no pins from the disk. But
**the seed of everyone who used the app in a browser**, and what every link opened in a browser showed,
for as long as they were in.

1. **Take it off the network, and do not turn it off.** Point DNS or the proxy at a page that says so. While
   it is up it can hand out code that takes seeds. Memory is evidence, and a restart loses it.
2. **Copy** the disk, the logs of the proxy and the CDN, and the CDN's audit log. kunai's own log has no
   client addresses.
3. **Find when it began**, or take the earliest day you cannot rule out. Everything below depends on it.
4. **Rotate everything** in [the operator's list](runbook-operator-key.md), from a clean machine: shell
   keys, the store, the CDN, the backup, the TLS key, the domain's account.
5. **Build a new box** from a commit you have checked. Compare what the app serves with the repository
   (`scripts/build-web.sh` makes the same bytes). Never repair the old one.
6. **Restore** a backup from *before* step 3 ([restore](runbook-restore.md)). Every record and block is checked
   against its signature or hash, so a backup cannot bring in a forged pin. It can bring
   back removed ones, and leave out what was deleted. If the store is a bucket, restore over it and run
   `fsck --read`.
7. **Leave links off.** The default of `restore` does that. The attacker saw the token of each link opened in a
   browser, and may have kept the grants of the others.
8. **Tell people**, at once and before you know all of it. By law you may have days. In these words or like
   them:

   > From <time> to <time> somebody else controlled this server.
   >
   > **If you used the web app in that time**, take your key as stolen. Someone who has it can read every pin
   > made with it, also those on other instances, and publish in your name. A key cannot be changed: make a new one,
   > publish again what still matters, and unpin the old pins.
   >
   > **If you opened a link in a browser in that time**, what it shows may have been read.
   >
   > **If you only used the command line**, your key was not sent to us and your pins stayed sealed. Run
   > `kunai verify` on what you depend on.
   >
   > All links are off. Make new ones.

9. **Afterwards** write down how they came in, add it to [production-readiness.md](production-readiness.md), and test the fix.

What this runbook cannot give back: there is no rotation of a seed, so step 8 asks people to start again.
