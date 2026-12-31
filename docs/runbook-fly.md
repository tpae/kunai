# Runbook: put kunai.io on Fly.io

One Machine with kunai and Kubo, one disk, the files in R2: an open alpha, live since 2026-12-31.
What is still open: [production-readiness.md](production-readiness.md).

| File | What |
| --- | --- |
| `deploy/fly/fly.toml` | The Machine, its disk and its ports |
| `deploy/fly/containers.json` | The two containers, and which secrets kunai gets. One that is not named there does not reach it: add the contact address and the names for the backups when you set them |
| `deploy/fly/kunai.env` | The settings, without secrets |
| `deploy/kunai.io.plans.toml` | The limits, and who may publish: anybody, `accounts = "optional"` |

Tried on Fly on 2026-12-31, at kunai.io with its certificate and with the files in R2: both containers
see the disk, data lasts through a restart, visitors are told apart, and an account that was let in
published a file of 24 MiB and a folder, shared them, changed one and removed them. Not tried yet:
backups, a restore.

It is an open alpha: anybody may publish, within the limits of `deploy/kunai.io.plans.toml`.

All commands are run at the top of the repository. Set this first:

```bash
export FLY_APP=kunai-io
```

## 1. The app, its address, its disk

This starts to cost money. The name has to be free on Fly; if you take another, change it in
`fly.toml` too. The disk's region is the one in `fly.toml`, and stays.

```bash
fly apps create kunai-io
fly volumes create kunaidata --size 20 --region sjc --snapshot-retention 14
fly ips allocate-v4          # dedicated: Kubo's port needs it
fly ips allocate-v6
```

## 2. The secrets

The files are in the private R2 bucket `kunai-blocks` (`deploy/fly/kunai.env`). Its key: in Cloudflare,
R2, Manage API tokens, *Object Read & Write*, for this bucket only. Backups go to a bucket with another
provider or account, with versioning on and a key for it alone. Run this, type the
lines yourself and end with Ctrl-D, so that no secret is in the shell's history:

```bash
fly secrets import --stage
```

```
AWS_ACCESS_KEY_ID=<id of the R2 key>
AWS_SECRET_ACCESS_KEY=<its secret>
KUNAI_CONTACT_EMAIL=<address>
KUNAI_BACKUP_TO=s3://<bucket>/kunai
KUNAI_BACKUP_S3_ENDPOINT=https://<endpoint>
KUNAI_BACKUP_ACCESS_KEY_ID=<id>
KUNAI_BACKUP_SECRET_ACCESS_KEY=<secret>
```

## 3. Deploy

```bash
fly deploy . --config deploy/fly/fly.toml --ha=false
fly machine list             # one Machine, not two
fly logs
```

`--ha=false` matters: a second Machine would have a disk and pins of its own.

## 4. The disk is the disk

Containers that say `/data is not` a disk have refused to start: stop here, and use
[a server of your own](runbook-kunai-io.md) or ask Fly. If they run, prove that data lasts:

```bash
fly ssh console --container kunai -C "df -h /data"        # about 20 GB
fly ssh console --container kunai -C "ls /data"           # kubo and kunai
```

Publish a pin (step 7), run `fly machine restart <id>`, and open the pin again. Do the same after a
second `fly deploy`.

## 5. Visitors are told apart

See where Fly's proxy connects from, while a page is open at `https://kunai-io.fly.dev`:

```bash
fly ssh console --container kubo -C "netstat -tn"         # the foreign address of :8080
```

If it is not in `172.16.0.0/12`, set its network as `KUNAI_TRUSTED_PROXIES` in `deploy/fly/kunai.env`
and deploy again. Then, after step 6, open links that do not exist from one network until the answer
is 429. From a second network it must still be 404. Try IPv4 and IPv6. And a visitor must not choose
the address: with `-H 'Fly-Client-IP: 203.0.113.9'` added, the first network must still get 429.

## 6. The name

```bash
fly certs add kunai.io       # says which DNS records to set
fly certs check kunai.io     # until it is issued
```

Set the `A` and `AAAA` records at the registrar's DNS. Then, from outside:

```bash
curl -s https://kunai.io/healthz              # up, accepting_pins
curl -sI http://kunai.io/ | head -1           # a redirect to https
curl -s -m 5 http://kunai.io:8090/healthz     # must not answer
nc -vz kunai.io 4001                          # Kubo answers
fly ssh console --container kubo -C "wget -qO- http://127.0.0.1:8090/healthz"
```

The last one is the detail: `"status": "ok"`, Kubo `ok`, and after some minutes a canary that worked.

## 7. Let people in

Anybody may publish. To close it again, set `accounts = "listed"` in `deploy/kunai.io.plans.toml` and
deploy. Then each person sends you both IDs that `kunai account` shows, the account's and that of the
account pin, which holds their list of pins, and you give each a plan (that both together make the
list work was not tried):

```bash
fly ssh console --container kunai -C "sh /etc/kunai/run.sh plan set <ID> free"
```

Every command of the operator goes this way: `run.sh` gives it the settings and the server's user.
They publish with `kunai publish --account`. Anybody can open a share link they are given.

Publish one, open its link in a private window, unpin it, and see the link refused. With `<token>`
from that link, `fly logs --no-tail | grep -F '<token>'` must print nothing.

## 8. Backups, before the first guest

The first runs ten minutes after the start, then one a day. `fly logs` says what it copied, or
`ERROR the backup failed`. **Nobody is told of a failure:** look at the date of `kunai.db` in the
bucket every week, until something watches it. Fly's daily snapshots of the disk, kept 14 days, are
the second copy.

To restore, with the server stopped:

```bash
fly secrets set KUNAI_PAUSE=1
fly ssh console --container kunai -C "sh /etc/kunai/run.sh restore s3://<bucket>/kunai --force"
fly secrets unset KUNAI_PAUSE
fly ssh console --container kunai -C "sh /etc/kunai/run.sh resync-kubo"
```

Try it once on a second app before you need it. What comes back and what does not:
[self-hosting.md](self-hosting.md#restoring).

Let a monitor ask for `https://kunai.io/healthz` every minute.

## 9. A new version

**A merge into `main` deploys.** The job `deploy` of `.github/workflows/ci.yml` waits for the fast jobs,
runs `scripts/deploy-fly.sh` and fails if the site does not come back. The slow gates run once a month
and by hand (`gh workflow run CI`), so run the ones that a larger change concerns. The site is away for a short time at each deploy. By hand it is the same script.

It needs a token that can do nothing but deploy this app. Once, and again before it ends after a year:

```bash
fly tokens create deploy -a kunai-io --name github-ci --expiry 8760h | gh secret set FLY_API_TOKEN --repo tpae/kunai
```

Before a merge that changes the format of the data ([CHANGELOG.md](../CHANGELOG.md) says so), back up:
a server that has brought the data to a new version cannot be followed by an older one, and then the
way back is the backup ([runbook-upgrade.md](runbook-upgrade.md)). Otherwise the way back is to revert
the merge on `main`, which deploys again.

## 10. Before strangers

As in [the other runbook](runbook-kunai-io.md#7-before-strangers).
