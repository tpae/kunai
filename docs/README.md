# What is in this folder

The rest is at the top of the repository: [README.md](../README.md) (what kunai is and how to use it), [SPEC.md](../SPEC.md) (what
the code does), [DECISIONS.md](../DECISIONS.md) (why), [CHANGELOG.md](../CHANGELOG.md), [SECURITY.md](../SECURITY.md) and
[REPORT.md](../REPORT.md) (the newest session's work).

## For who uses kunai

| File | What it is for |
| --- | --- |
| [agents.md](agents.md) | Giving kunai to an agent: `curl`, the command line, or `kunai mcp` |
| [agents/SKILL.md](agents/SKILL.md) | The skill file to install for an agent |
| [agents/agents.txt](agents/agents.txt) | What an instance answers at `/agents.txt`; read by agents |
| [mirroring.md](mirroring.md), with [examples/kunai-mirror.yml](examples/kunai-mirror.yml) | Keeping a pin in step with a repository on GitHub |

## For who runs an instance

| File | What it is for |
| --- | --- |
| [self-hosting.md](self-hosting.md) | Everything about a server: setting it up, putting it on the internet, and why each step is there |
| [runbook-fly.md](runbook-fly.md) | The first launch of kunai.io, on Fly.io, step by step |
| [runbook-kunai-io.md](runbook-kunai-io.md) | The same on a Linux server of your own |
| [plans.md](plans.md) | Limits: what a pin or an account may store and upload |
| [runbook-upgrade.md](runbook-upgrade.md) | A new version of kunai-server, and the way back |
| [runbook-backup.md](runbook-backup.md), [runbook-restore.md](runbook-restore.md) | Every night, and the day it is needed |
| [runbook-report.md](runbook-report.md), [runbook-removal.md](runbook-removal.md) | Somebody reports a link; something must go |
| [runbook-operator-key.md](runbook-operator-key.md), [runbook-compromise.md](runbook-compromise.md) | A secret of the operator leaked; somebody was in the server |
| [official/](official) | The texts that an instance can publish as its own pins |

## For who decides whether to trust it

| File | What it is for |
| --- | --- |
| [production-readiness.md](production-readiness.md) | What is missing or untested, how bad each is, and the evidence |
| [threat-model.md](threat-model.md) | Who might attack, what they can do, and what kunai promises |
| [crypto-review-brief.md](crypto-review-brief.md) | For the reviewer from outside: each construction and the open questions |
| [v1-freeze.md](v1-freeze.md) | What must be true before the format is declared v1, and who must do it |
| [performance.md](performance.md), with samples in [bench/](bench) | How fast it is, and what one server carries |
| [smoothness.md](smoothness.md) | What a person sees while a page of the web app loads, before and after, and every kind of motion |
| [durability.md](durability.md) | Every write that has to last, and what a power cut can lose |

## For who works on kunai

| File | What it is for |
| --- | --- |
| [decisions-in-force.md](decisions-in-force.md) | One line for each decision that stands, by subject |
| [dependencies.md](dependencies.md) | What kunai is built from, its licences, and how that is checked |
| [fuzzing.md](fuzzing.md) | The fuzz targets, their corpus and what they found |
| [releases.md](releases.md) | Making and signing a release |
| [design-rotation.md](design-rotation.md) | A design that is not built: changing a pin's key, and letting another key write |
| [screens/](screens) | Pictures of the app as it is |
| [history/](history/README.md) | The reports of earlier sessions, and older measurements, as they were written |
