# Releases, and who signs them

Two things are signed with one key, the release key: the archives that `scripts/install.sh` fetches, and the manifest of the
web app that `kunai check-app` holds an instance to. The key belongs to the owner of the project. No session, no CI job and no server
has it, and none needs it.

**The release key today:** none. The source has a placeholder, `scripts/install.sh` refuses to install, and `kunai check-app` needs `--key`.

## Make the key, once

On a machine you trust, not in CI and not in a cloud session:

```bash
ssh-keygen -t ed25519 -C kunai-release -f ~/.ssh/kunai-release
```

- Give it a passphrase. The private key is the file without `.pub`.
- Keep a copy of the private key offline: on paper or on a disk in a drawer. Whoever has it and its passphrase can release as you.
- Use it for nothing else. The signatures carry the purpose `kunai-release`, so one made for a commit or a login is none for a release.

Put the public key into the source, write it into this file, where the placeholder is named, and commit:

```bash
scripts/release-sign.sh key ~/.ssh/kunai-release.pub
```

Announce the key somewhere that is not GitHub too: a site of your own, a profile. Those who install can compare.

## Release a version

1. Set the version in `Cargo.toml`, write its section in `CHANGELOG.md`, run `scripts/build-web.sh` and `scripts/verify.sh all` (or `gh workflow run CI`, for about 500 paid minutes).
2. Sign the app's manifest and commit the signature. Any later change to a script, a style, a font, the WebAssembly or the version makes it wrong, and
   `kunai check-app` says so.

   ```bash
   scripts/release-sign.sh app ~/.ssh/kunai-release
   ```

3. Tag that commit and push the tag. CI builds the archives and leaves a **draft** release.
4. Build the Linux archives yourself and compare their SHA-256 with the ones CI made. The builds are reproducible, so they are equal,
   and if they are not, do not sign. Then sign and publish:

   ```bash
   scripts/release-sign.sh release ~/.ssh/kunai-release v0.2.0
   ```

## Verify by hand

```bash
echo "kunai $(grep ^ssh-ed25519 crates/kunai-cli/src/release.pub)" > signers
ssh-keygen -Y verify -f signers -I kunai -n kunai-release -s SHA256SUMS.sig < SHA256SUMS
```

## Is this instance serving a release?

```bash
kunai check-app https://kunai.io
```

It fetches the manifest and its signature, every file the manifest names, and every page. It checks that the files are the ones that were signed, that each page loads those files
with their hashes and nothing else, and that the page's policy keeps the browser from running anything else. It prints the version and the build, which the app shows under "More",
and ends with 1 if anything is wrong.

What it shows is what the server gave **this machine, now**. A server that wants to attack one person can give that person's browser other pages and
everybody else the right ones. `check-app` asks with a browser's headers, so telling them apart takes effort, but it is not proof. Run it from more than one place, and on a timer.
A signature also does not say that a release is the newest: `check-app` prints which one it is.

## If the key is lost or stolen

- **Lost:** make a new one, put it into the source with `release-sign.sh key`, release. Old installers refuse new releases, and old CLIs say that the app
  is not signed by the key they know. People have to fetch the new installer. Say why, in the places where you announced the old key.
- **Stolen:** the same, at once, and take down releases that you did not make. There is no revocation list: whoever still has the old installer trusts the old key.
