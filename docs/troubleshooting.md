# Troubleshooting

Find the symptom, run what the second column says, then do what the third says. For people and for agents.

Never put a real share link, a key file or `KUNAI_SEED` into a report or a log while you look for a fault. A pin
made for the purpose will do.

- [First checks](#first-checks)
- [The command line](#the-command-line)
- [Git](#git)
- [Share links](#share-links)
- [A server: what `/healthz` says](#a-server-what-healthz-says)
- [A server: what visitors see](#a-server-what-visitors-see)
- [Storage](#storage)
- [Kubo and IPFS](#kubo-and-ipfs)
- [Docker and building](#docker-and-building)
- [Tests](#tests)
- [When nothing here fits](#when-nothing-here-fits)

## First checks

On a client:

```bash
kunai --version
kunai key path                                # where the key is; never its content
curl -s "${KUNAI_INSTANCE:-https://kunai.io}/healthz"   # {"accepting_pins":true,"up":true}
```

On a server with the shipped Compose stack, on the machine itself:

```bash
docker compose -f deploy/compose.yaml ps
docker compose -f deploy/compose.yaml run --rm --no-deps kunai check   # the whole configuration; changes nothing
curl -s http://127.0.0.1:8090/healthz | python3 -m json.tool           # the operator's detail
docker compose -f deploy/compose.yaml logs --tail 100 kunai
```

Every error of the HTTP API begins with a code, such as `plan_limit: …`. [http-api.md](http-api.md) lists all codes. Add
`Accept: application/json` to get it as JSON.

## The command line

| It says | Why | Do |
| --- | --- | --- |
| `no key file at … and KUNAI_SEED is not set` | This machine has no key, and the command needs one | If you have a key elsewhere, copy its file or run `kunai key restore` with the recovery phrase. Otherwise `kunai key new` |
| `this machine holds another key, in …` | A restore would write over a key | Move that file somewhere safe first. It may be the only copy |
| `this pin is private …` | A pin's own address opens for its owner's key alone | Ask the owner for a share link, or set `KUNAI_SEED` or `KUNAI_CONFIG_DIR` to the key that made it |
| `this link does not work: …` | See [Share links](#share-links) | |
| `this link would show possible secrets …` | The scanner found something like an API key in what the link would open, perhaps in an older version | Take it out, publish again and remove the old version (`kunai unpin <pin> --version <n>`). Change the secret if it was ever shared. `--allow-secrets` is for a false alarm, and a person decides that |
| `rollback: the source served head sequence …` | The instance shows an older version than this machine has seen: a restored backup, or an instance that hides versions | Ask the operator. Only if you accept that the newer versions are lost, run it again with `--accept-rollback` |
| `… the answer does not match the hash …` | A block was changed on the way or in the store | Try again. If it stays, the server's store or a proxy is damaged: `kunai-server fsck --read` |
| `upload interrupted; run the same command again to resume …` | The connection broke | Do that. What arrived is kept for a day |
| `the pin kept changing; try again` | Several writers at once | Try again; for one pin let one machine write at a time |
| `this version is over the … plan's … limit` or `plan_limit` | The instance's limits | `kunai account` shows them. Remove old versions with `kunai prune`, or ask the operator ([plans.md](plans.md)) |
| `account_required` or `blocked` | The instance takes pins of certain accounts only | Send the operator the ID that `kunai account` shows |
| The command waits and says for how long | A rate limit (429) | Let it wait. It goes on by itself |
| `unsupported schema …: made by a newer kunai`, or `needs_newer_kunai` | This program is older than the one that wrote the pin | Install the newest release |
| `… is an instance from before links could be waited on` | The instance is older than this program | Its operator has to update it |
| A new pin is not in `kunai pins` | The list in the account pin is behind | `kunai pins --rebuild` finds pins from the key alone |
| Certificate errors behind a company's proxy | The proxy opens TLS with a certificate of its own | On Linux name its CA file in `SSL_CERT_FILE`; on macOS add it to the keychain |

`kunai verify <pin or link>` checks everything that is stored for a pin, and `kunai verify … --gateway <url>` checks it through a
public IPFS gateway, without trusting the instance.

## Git

| Symptom | Why | Do |
| --- | --- | --- |
| `git: 'remote-kunai' is not a git command` | `git-remote-kunai` is not on `PATH` | Install the CLI ([README](../README.md#install)); both programs have to be in one directory on `PATH` |
| `this share link covers one path, and a git commit covers a whole pin` | The link is for a folder or file | `kunai get <link> -o <dir>`, or ask for a link to the whole pin |
| `this remote is a share link, which can only be read` | Pushes need the owner's key | Push to `kunai://<instance>/<pin>` with the key, or `kunai fork` the link |
| `others kept pushing to this pin first; push again` | Two pushes met | `git pull`, then push again |
| A push to the default branch is refused as not a fast-forward | The default branch never loses versions | `git pull` first, or make another branch the default: `kunai branches <pin> --default <name>` |
| `(kunai rule: …)` after a commit ID | The commit holds something that a pin cannot store, such as a file name that is not UTF-8 | The message names the rule and the file. [cli.md](cli.md#how-it-works) has the rules |
| `git pull` stopped working on a clone by share link | The link ended | Ask for a new link and `git remote set-url origin …` |
| A clone of a repository with large files is slow | Each version of a file is fetched whole | `git clone --depth 1` |

`GIT_TRACE=1` and `GIT_TRANSPORT_HELPER_DEBUG=1` show what git asks the helper. Their output can hold the remote's address, and so a link's token.

## Share links

One answer stands for all of these, on purpose: the link expired, was revoked, was opened and its window is over, was not copied letter for
letter, or never existed. So:

1. Compare the address with what the owner has, to the last character.
2. The owner runs `kunai links <pin>`, which shows each link and when it ends, and makes a new one with `kunai share`.

| Answer | Meaning |
| --- | --- |
| 404 `link` | As above |
| 404 `version_not_found`, `not_found` | The link works, and this version or path is not there. `<link>/about` and `<link>/ls` say what is |
| 409 `never_changes` | You waited on a link that shows one fixed version |
| 410 `removed`, `removed_by_instance`; 451 `denied` | The content was removed by its author or by the operator |
| 429 | Too many requests, or wrong links, from your address. `Retry-After` says when to come back |

## A server: what `/healthz` says

The public address says only whether the instance is up and takes pins. The detail is at the operator's address, `KUNAI_OPERATOR_BIND`
(127.0.0.1:8090 in the Compose stack).

| You see | Do |
| --- | --- |
| No answer at all | `docker compose … ps` and the log. A setting that is wrong stops the start, and the log's last line names it. So does `check` |
| 503, `"blockstore"` not `ok` | The store does not answer. Look at the bucket's keys and endpoint, or the disk. kunai looks every second and goes on by itself |
| 503, `"index"` not `ok` | The database takes no writes: a full disk, or wrong rights on `KUNAI_DATA` |
| `"degraded": ["kubo"]` | Publishing goes on. Restart Kubo and not kunai, and see [Kubo and IPFS](#kubo-and-ipfs) |
| `"degraded": ["disk"]` | The disk is over `KUNAI_DISK_HIGH_WATER_PCT` (90). New pins get 507 `instance_full`. Free space or give it a larger disk |
| `"degraded": ["purge"]` | The CDN refuses purges, so removed content may still be in its cache. Check `KUNAI_CF_TOKEN` and `KUNAI_CF_ZONE` |
| `"degraded": ["canary"]` | The server could not publish, read or remove a pin of its own. The log says which step |
| `"degraded": ["sample"]` | The index and the store disagree: `kunai-server fsck` |

[self-hosting.md](self-hosting.md#metrics) lists the metrics, and `deploy/alerts.yml` has alert rules for them.

## A server: what visitors see

| Symptom | Why | Do |
| --- | --- | --- |
| 429 for everybody at once | Behind a proxy all visitors look like one address | Set `KUNAI_TRUSTED_PROXIES` ([self-hosting.md](self-hosting.md#tls-and-client-addresses)) |
| Every signed command is refused, or links point elsewhere | `KUNAI_PUBLIC_URL` is not the address that people use | Set it right. It is part of every signature and link, so do not change it later |
| Commands are refused for their time | The server's or the client's clock is off by more than five minutes | Set the clock |
| `kunai wait` breaks off after some seconds | The proxy in front gives up first | Let it wait 60 s, or set `KUNAI_WAIT_MAX` lower |
| The app stays empty or says that a script was refused | A cache serves files of an older build, so their hashes do not fit | Purge the CDN. It must keep the app's caching headers as they are |
| No passkey, or the key is kept unsealed | The page is at plain `http://` and not localhost; browsers have no WebCrypto or passkeys there | Use HTTPS |
| 503 `busy` | All upload streams are taken | It passes. See `KUNAI_MAX_STREAMS` |

## Storage

Before you repair anything, copy the data aside, and make sure that no second server runs on the same store: two servers on one store destroy blocks.

```bash
docker compose -f deploy/compose.yaml exec kunai kunai-server fsck
```

says what disagrees and changes nothing. [self-hosting.md](self-hosting.md#checking-what-is-stored) says what each line means and what `--repair` can set right.

| Lost | Do |
| --- | --- |
| Blocks | `restore` from a backup. Nothing else has them ([operations/restore.md](operations/restore.md)) |
| The index | The same. Without a backup, `kunai-server reindex`: pins and versions come back, links and accounts do not |
| Kubo's data | `kunai-server resync-kubo`. Nothing is lost |
| The server refuses to start: the data is of a newer version | An older kunai-server was started on newer data. Start the newer one, or go back with the backup ([operations/upgrade.md](operations/upgrade.md)) |
| The server refuses to start: another one is serving | A second server holds the lock in `KUNAI_DATA`. Stop that one |

## Kubo and IPFS

Kubo only announces pins. When it is away, nothing that visitors do fails.

| Symptom | Do |
| --- | --- |
| `kubo_queue.oldest_secs` grows while Kubo is up | Look for Kubo's errors in kunai's log, then restart Kubo |
| `kubo_queue.depth` is large after many publishes | Wait: Kubo takes about 300 versions a second |
| A public gateway does not find a pin | It can take minutes. `kunai verify <pin> --gateway <url>` names what is missing. From a machine behind a router, forward port 4001 (TCP and UDP); `scripts/local.sh status` says how the node is connected |
| Gateways find the records and not the blocks | The store's public address is not reachable: `kunai-server check-block-url` |
| Kubo's volume was lost or is from an old version | Empty it, start, and run `kunai-server resync-kubo` |

## Docker and building

| Symptom | Do |
| --- | --- |
| `Docker is not running`, or no daemon in a container or cloud sandbox without an init system | `nohup dockerd >/tmp/dockerd.log 2>&1 &`; `scripts/setup.sh` does it |
| The image does not build behind a proxy that opens TLS | `KUNAI_BUILD_CA=<the proxy's CA file> scripts/docker-build.sh` |
| The build is killed | Building needs about 4 GB of memory, more than running |
| Port 8080, 8090 or 4001 is taken | Change it in `deploy/.env` (`deploy/env.example` names the settings) |
| A server run from source refuses new pins | The disk is over 90% full: `KUNAI_DISK_HIGH_WATER_PCT` |

## Tests

| Symptom | Do |
| --- | --- |
| Port 5001 or 8088 is taken, or a test says that Kubo does not answer | `KUNAI_KUBO_CONTAINER`, `KUNAI_KUBO_RPC_PORT` and `KUNAI_KUBO_GW_PORT` move the offline Kubo. After a restart of Docker its container is gone: `scripts/kubo-offline.sh start` |
| The test without Kubo fails with 503 | `KUNAI_TEST_KUBO` is set and names a stopped node. Unset it |
| The vectors gate finds no Python packages | `eval "$(scripts/setup.sh --env)"` |
| A browser test does not find `playwright` | `export NODE_PATH=$(npm root -g)` |
| `scripts/verify.sh web` says that the WebAssembly is not what the source gives | Run `scripts/build-web.sh` and commit what it wrote. A moved line in `kunai-core` is enough to change it |
| Tests of `strace` fail with "Operation not permitted" | `sudo sysctl kernel.yama.ptrace_scope=0` |

## When nothing here fits

Open an [issue](https://github.com/tpae/kunai/issues/new/choose) with the version, the command, the whole message and what you expected. If it lets
somebody read, change or stop what they should not, follow [SECURITY.md](../SECURITY.md) instead.
