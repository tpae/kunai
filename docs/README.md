# Documentation

Start with the [README](../README.md). When something fails: [troubleshooting.md](troubleshooting.md).

## Using kunai

| | |
| --- | --- |
| [cli.md](cli.md) | Every command, and how kunai works with git |
| [agents.md](agents.md) | Giving kunai to an agent: `curl`, the command line, or `kunai mcp`. The fields of `--json` |
| [agents/SKILL.md](agents/SKILL.md), [agents/agents.txt](agents/agents.txt) | The skill file to install for an agent, and what every instance answers at `/agents.txt` |
| [mirroring.md](mirroring.md) | Keeping a pin in step with a repository on GitHub |
| [troubleshooting.md](troubleshooting.md) | Symptoms, what to run, and what to do |

## Running an instance

| | |
| --- | --- |
| [self-hosting.md](self-hosting.md) | Everything about a server: settings, storage, proxies, metrics, backups |
| [operations/linux-server.md](operations/linux-server.md) | Putting one on the internet, step by step |
| [operations/fly.md](operations/fly.md) | How kunai.io runs, on Fly.io |
| [plans.md](plans.md) | Limits: what a pin or an account may store and upload |
| [operations/upgrade.md](operations/upgrade.md) | A new version, and the way back |
| [operations/backup.md](operations/backup.md), [operations/restore.md](operations/restore.md) | Every night, and the day it is needed |
| [operations/report.md](operations/report.md), [operations/removal.md](operations/removal.md) | Somebody reports a link; something must go |
| [operations/operator-key.md](operations/operator-key.md), [operations/compromise.md](operations/compromise.md) | A secret of the operator leaked; somebody was in the server |
| [official/](official) | The guides that are built into an instance |

## How it works

| | |
| --- | --- |
| [architecture.md](architecture.md) | The parts, storage, IPFS, the web client |
| [protocol.md](protocol.md) | The format: records, encoding, keys, encryption, links, timestamps |
| [http-api.md](http-api.md) | Every address, error and limit |
| [threat-model.md](threat-model.md) | Who might attack, what they can do, what kunai promises, and what it cannot |
| [durability.md](durability.md) | Every write that has to last, and what a power cut can lose |
| [performance.md](performance.md) | How fast it is, and what one server carries |

## Working on kunai

| | |
| --- | --- |
| [CONTRIBUTING.md](../CONTRIBUTING.md) | Setup, layout, tests, pull requests |
| [scripts/README.md](../scripts/README.md) | Every script and gate |
| [dependencies.md](dependencies.md) | What kunai is built from, its licences, and how that is checked |
| [fuzzing.md](fuzzing.md) | The fuzz targets and how to run them |
| [releases.md](releases.md) | Making a release, and checking one |
