# Kunai iteration 2, session 5: the web app

The app from the canvas "Kunai app UI" is built: every artboard has a page or
state, in dark and light and at phone width. All of milestones 0 and A to F
are in. No record format, encoding rule or link format changed. Choices are
D128 to D142 in [DECISIONS.md](../../../DECISIONS.md). The artboards are in
[docs/design](../../../docs/design), and a picture of each built screen, under the same
name, in [docs/screens](../../../docs/screens).

## How to check it

```bash
scripts/setup.sh
```

```bash
eval "$(scripts/setup.sh --env)"
```

```bash
scripts/verify.sh all
```

`scripts/verify.sh s5` runs only this session's gate, `scripts/browser-test.sh`
only the browser tests.

**Result:** `scripts/verify.sh all` passed on commit `0f4c20f`, in 28 minutes on a
4-CPU cloud machine. Only this report changed after it. Tests marked
`#[ignore]` (the scale tests and one in the git suite) are not part of it, as before.

The first full run stopped in milestone 7: `pending_deletes_survive_a_restart`,
a test from session 3, looked for a list entry in the moment between the
server deleting a file and removing the entry. The server's order is right. The
test now waits for both; it passed ten times under load and in the second full run.

## What was built, and the command that shows it

Browser tests are run as `scripts/browser-test.sh tests/browser/<name>.cjs`.

| | What | Shown by |
| --- | --- | --- |
| 0 | One install command gives `kunai` and `git-remote-kunai`. README and app show the same command | `scripts/install-test.sh` |
| 0 | `/healthz` is 200 while kunai serves and takes writes; `degraded: ["kubo"]` when only Kubo is down | `cargo test -p kunai-server --test e2e -- healthz_is` |
| A | Side panel, rail, search in the browser, shortcuts, theme switch, plan usage | `s5-shell` |
| B | Text, code, data, HTML source, repository pages, versions, link panel, verification, the three error states | `m5-web`, `m6-private`, `m7-repo`, `fixes`, `m0-rollback` |
| C | New pin, just pinned, secret warning, over the limit, new version with diff, passkey, key file | `m4-passkey`, `m5-web`, `m6-private` |
| D | A folder from the browser: same root tree as the CLI, private one opened with `kunai get` and `git clone`, limits and secrets before upload, cancel, 96 MiB in 1,500 files | `s5-folder` |
| D | Memory does not follow the folder: the page grew by 62 MB for 24 MiB and 78 MB for 96 MiB (the full gate measured 61 and 81; Chromium) | `s5-memory` |
| E | Official pins: published by script, listed for visitors, badge only from the configuration | `scripts/official-test.sh` |
| F | The seven phone layouts | `s5-screens`, `s5-shell` |
| All | Every artboard's screen in both themes, with checks of text contrast, names of controls and visible focus. New pin, sign in and folder upload by keyboard alone | `s5-screens`, `s5-shell` |

Every browser test also fails on a request to another host, a link key in a
request or a referrer, a broken content policy, or an error in the console.

## Where the build differs from the canvas, and why

| Canvas | Build | Why |
| --- | --- | --- |
| `cargo install kunai-cli` | `cargo install --git … kunai-cli --locked` | The crates are not on crates.io |
| ⌘N for a new pin | Alt+N | Browsers do not give a page ⌘N or Ctrl+N |
| Views and their chart | Left out | As instructed; nothing counts views |
| "Page" beside "Source" on an HTML pin | Source only | As instructed |
| Words that a change is never lost or content cannot be removed | "Every version kept until you unpin it" | As instructed |
| "[WHO MAKES KUNAI, AND WHERE]" in About | Left out | Nobody has said what goes there |
| "[CONTACT EMAIL]" | `KUNAI_CONTACT_EMAIL`; without it About says that no address is set | As instructed |
| A tick box for `.git` | Listed, cannot be ticked | Git history is not pinned by the CLI either |
| Two greys | Slightly stronger | Under 4.5 to 1 |
| Editing a folder pin | Not offered; CLI or git | There is no multi-file editor |
| "Add files" | A small menu, Files or A folder | A browser has a separate picker for each |
| Not drawn | Text over 1 MiB offers "Pin it as a file"; an upload says when the server asked for a pause | States that come up in use |
| Link copied at once | Text: before the upload ends. Folder: when it has ended | A folder's link is not worth sending while the upload can still fail |

## What did not work as the instructions assumed

- **"The same folder gives the same root tree" holds when the same files are
  chosen.** The chooser leaves out `.env`, `.DS_Store`, dependencies and build output,
  as in the canvas. `kunai publish` leaves out only what `.gitignore` names. With
  such files in the folder the defaults differ. Tested both ways (D136).
- **Folders with symlinks or executable files** give another tree, because a
  browser does not tell the page about either. Chromium leaves symlinks out, and
  in one case seen, a link to a folder beside it, the files of the real folder
  too, without any sign to the page. Use the CLI for those.
- **The install command works for the public only after two steps of yours.**
  The repository is private, and `--git` installs the default branch,
  `claude/kunai-v1`, which does not have this work yet. The test installs from a clone of this branch.
- **Old session tests** looked for the old pages' markup. They were moved to
  the new pages; what they check is the same.

## Stubbed or incomplete

- A cancelled or broken folder upload starts over; it does not resume.
- "Turn off" is a new key that this browser does not show. There is no
  record that says a link is off (D138).
- "+a −b" is shown for single-file pins only. The version beside a file looks
  back at most 20 versions.
- `kunai update <folder>` without `--title` drops the title, as before, so the
  app then shows "Untitled folder".
- Whether the app is comfortable with a screen reader was not tried, only that names, roles, focus and contrast are right.

## Verified only offline

- Everything ran against `localhost` in headless Chromium: no TLS, no
  Cloudflare, no public IPFS gateway.
- **Only Chromium.** Not Safari, not Firefox, no real phone. Phone screens are
  Chromium at phone width.
- **Passkeys** were a virtual authenticator, not a device.
- Sign-in, clipboard and WebAuthn need HTTPS or `localhost`; a plain `http://` host name was not tried.
- That content can be fetched from other gateways is not claimed in the app.
- `scripts/official-pins.sh` ran against a local instance, not a deployed one.

## What you need to do by hand

- Merge this branch into the default branch, and make the repository public, before
  you show the install command to anyone.
- Try the app in Safari and Firefox and on a phone, with a real passkey.
- Set `KUNAI_CONTACT_EMAIL`, and publish the official pins with your key
  (docs/self-hosting.md, "Official pins").
- Say what About should say about who makes kunai.
- Decide whether `kunai publish` should also leave out `.env` and the like by default.
