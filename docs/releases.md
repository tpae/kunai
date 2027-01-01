# Releases

A release is made by GitHub Actions from a tag, and nowhere else
([release.yml](../.github/workflows/release.yml)). It holds:

| File | What it is |
| --- | --- |
| `kunai-<machine>.tar.gz`, four of them | `kunai` and `git-remote-kunai`, for Linux (static) and macOS, x86-64 and arm64 |
| `app-manifest.txt` | The SHA-256 of every file of the web app in this version. `kunai check-app` reads it |
| `SHA256SUMS` | The version, and the SHA-256 of the files above |

Each file has an [attestation](https://docs.github.com/en/actions/security-for-github-actions/using-artifact-attestations):
a signed statement, in a public log, that this repository's workflow built it, from which commit.

## Check a release

`scripts/install.sh` checks the version and the SHA-256. To check who built an archive, download it from the
[releases](https://github.com/tpae/kunai/releases) and ask [`gh`](https://cli.github.com):

```bash
gh attestation verify kunai-x86_64-unknown-linux-musl.tar.gz --repo tpae/kunai \
  --signer-workflow tpae/kunai/.github/workflows/release.yml
```

The Linux archives are meant to be reproducible: `scripts/release-build.sh` on the same commit, with the compiler
and the zig that the workflow names, should give the same bytes.

What these checks are worth:

- **The checksum** finds a damaged download or one of another version. It comes from the same release, so it
  finds nothing if somebody replaced both.
- **The attestation** also finds files that were put into a release by hand.
- **Neither** helps against whoever can push to this repository or has its owner's GitHub account: they can change the source, tag it and have
  the workflow build it. There is no key outside GitHub. Whoever needs more builds from source that they read.

## Is this instance serving a release?

```bash
kunai check-app https://kunai.io
```

It fetches the instance's manifest, every file the manifest names, and every page. It checks that the manifest is the one in the release of that version on GitHub, that the files
are the ones it lists, that each page loads those files with their hashes and nothing else, and that the page's policy keeps the browser from running anything else. It prints the
version and the build, which the app shows under "More", and ends with 1 if anything is wrong.

- kunai.io deploys every change that is merged. Between two releases it may serve a newer app than the release, and `check-app` says so.
- For a build of your own, hold the instance against what that build prints:

  ```bash
  kunai-server app-manifest > manifest.txt
  kunai check-app https://kunai.example --manifest manifest.txt
  ```

- What it shows is what the server gave **this machine, now**. A server that wants to attack one person can give that person's browser other pages and
  everybody else the right ones. `check-app` asks with a browser's headers, so telling them apart takes effort, but it is not proof. Run it from more
  than one place, and on a timer.
- It does not say that a release is the newest: it prints which one it is.
- `KUNAI_RELEASES` names another address to ask for releases, as in `scripts/install.sh`.

## Make a release

For those who maintain kunai. Once, in the repository's settings:

- **Environments → `release`:** add yourself as a required reviewer, and allow only tags `v*`. Nothing is then published before you approve it.
- **Rules → tags `v*`:** let only maintainers create them, and nobody move or delete them.
- The repository has to be public. The installer could not fetch the files otherwise, and GitHub keeps attestations of private repositories for paying organizations.

For each release:

1. Set the version in `Cargo.toml`, run `scripts/build-web.sh`, and write the section `## <version>` in `CHANGELOG.md`.
2. Merge that, and run the slow checks: `gh workflow run CI`.
3. Run the **Release** workflow by hand on `main`. It builds and checks everything and publishes nothing.
4. Tag the commit and push the tag:

   ```bash
   git tag v0.2.0 && git push origin v0.2.0
   ```

5. Approve the `publish` job. It attests the files, uploads them to a draft and publishes it. A version with a hyphen, such as `v0.2.0-rc.1`, becomes
   a prerelease, which the installer does not take unless `KUNAI_VERSION` names it.

If `publish` fails half way, delete the draft and run the job again.

**A bad release:** delete it or mark it as a prerelease, so that the installer goes back to the one before, and release a fixed version. Do not use a version number
twice. If the account or the repository was broken into, say so in a [security advisory](https://github.com/tpae/kunai/security/advisories), with the SHA-256 of the bad files.
