# Mirroring a GitHub repository

This keeps a kunai pin in step with a repository on GitHub: after every push there, a GitHub Actions
workflow pushes all branches and tags to the pin, sealed and signed on the runner. The workflow is
[examples/kunai-mirror.yml](examples/kunai-mirror.yml). It is an example; kunai's own repository does not run it.

It goes one way. What is pushed to the pin from elsewhere is undone by the next run. The versions stay
until you prune them.

## Set it up

1. **Make a seed for this mirror alone**, on your own machine. Never use your own: see
   [What the secret can do](#what-the-secret-can-do-if-it-leaks).

   ```bash
   export KUNAI_CONFIG_DIR=~/kunai-mirror KUNAI_INSTANCE=https://<your instance>
   kunai key init
   kunai new            # prints the address of the pin, kunai://<instance>/<pin id>
   ```

2. **Push once by hand**, from a full clone. That makes the pin, and shows whether it fits your plan.

   ```bash
   git clone --mirror https://github.com/<owner>/<repository> mirror.git && cd mirror.git
   git push <the address> 'refs/heads/*:refs/heads/*' 'refs/tags/*:refs/tags/*'
   kunai branches <the address>       # the default branch has a star; --default <name> changes it
   ```

3. **Tell GitHub**, under Settings, Secrets and variables, Actions:

   | Kind | Name | Value |
   | --- | --- | --- |
   | Secret | `KUNAI_SEED` | What `kunai key export` prints |
   | Variable | `KUNAI_PIN` | The address from step 1 |
   | Variable | `KUNAI_VERSION` | A release of kunai, by its tag |

4. **Copy the workflow** to `.github/workflows/kunai-mirror.yml` on the default branch, and run it once
   by hand from the Actions tab.

5. **Back up `~/kunai-mirror/seed`.** GitHub never shows a secret again, and without the seed nobody can
   push to the pin or open it.

`KUNAI_VERSION` must be a release that knows branches. **There is none yet, and kunai's repository is private,** so for now
a runner can fetch neither the installer nor the source, and this workflow has not run on GitHub. Its push has a test
(`the_mirroring_example_mirrors`). Once the repository is public, and until there is a release, replace the install step by a
build from a commit you have looked at: `cargo install --git https://github.com/tpae/kunai --rev <commit> --locked kunai-cli`.
It takes minutes on every run unless you cache `~/.cargo/bin`.

To let others read the mirror, make share links: `kunai share <pin id> --expires never`. A link follows the pin's
default branch, or `--branch` and `--tag` name another. People with a link can clone from it.

## What it does and does not do

- **All of it each time.** A run compares every branch and tag and sends what the pin lacks. A run that failed, or was
  skipped because a newer one waited, is made up for by the next.
- **Forced pushes and deletions follow** on every branch but the pin's default one, and for tags. No version is
  removed: what a forced push left behind is stored and counted until `kunai prune <pin id>`.
- **A forced push to the default branch is refused**, by kunai, always. The run fails and the other names are still
  mirrored. If the rewrite was meant, make another branch the default, run the workflow again, and change it back:
  `kunai branches <pin id> --default <other>`. The same goes for a default branch that was renamed or deleted on GitHub.
- **Commit IDs are the same**, with signatures, tags and merges. Submodules are pointers, and Git LFS files are the pointer files
  that git has.
- **Not mirrored:** pull requests (`refs/pull/*`), notes, issues, releases, and the choice of the default branch.
- **Secrets in the history** are reported and pushed, as only the seed's holder can open the pin. `kunai share` refuses a link
  that reaches one.
- **A fresh runner remembers nothing.** kunai's check against an instance that answers with an older state than you saw
  before works from a file on the machine that saw it, so a runner does not have it. Your own clone does.

## What the secret can do if it leaks

The seed is the pin's owner. There are no lesser keys: no "push only", no expiry. Whoever has it can, from
anywhere:

- **read everything** in every pin made with that seed: all branches, all versions, also those from before and after a re-key;
- **push anything**, signed so that every reader's check passes. Readers of a share link that follows a
  branch would get it as yours;
- **move and delete names**, and **remove versions or the whole pin** from the instance;
- **make share links**, list yours and end them;
- **use up the plan** of the seed's account, and of an account the pin was linked to with `kunai claim`.

It cannot read or change anything on GitHub, or pins made with another seed. That is why the mirror gets a seed of its own.

**Who can get at it.** GitHub hides secrets in logs and does not give them to workflows from forks. But everybody who may push a branch to
the repository can push a changed workflow that sends the secret away, and so can any action or program that runs in the same step. So the seed is
given to the push step alone, which runs `git` and `kunai` and nothing from the repository. If not everybody who can push should
have the seed, put the secret in an [environment](https://docs.github.com/actions/deployment/targeting-different-environments)
that only the default branch may use, add `environment: <name>` to the job, and run it by `schedule` in place of `push`.

**If it leaked.** A seed cannot be changed, and `kunai rekey` does not help: the new keys come from the same seed.

1. Delete the secret on GitHub, and stop the workflow.
2. Take what was in the pin as read. For a public repository that is nothing new.
3. Remove the pin: `kunai unpin <pin id>`. Its share links end. Copies on other machines and IPFS nodes stay.
4. Start again at step 1 above with a new seed. The pin has a new address, so give out new links. The commits are
   still on GitHub, and have the same IDs in the new pin.
