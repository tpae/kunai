# Runbook: an instance on a Linux server

One server with Docker, on the internet with HTTPS, and at first only accounts you let in may publish. `kunai.example`
stands for your domain. The reasons for each step are in
[self-hosting.md](../self-hosting.md#put-it-on-the-internet-step-by-step). kunai.io itself runs on [Fly.io](fly.md).

| File | What |
| --- | --- |
| `deploy/server.env.example` | The settings. Copied to `deploy/.env` on the server |
| `deploy/plans.example.toml` | The limits, and who may publish. Copied to `deploy/plans.toml`. There, set `accounts = "listed"` to let in only accounts you name, `"optional"` for everybody ([plans.md](../plans.md)) |
| `deploy/compose.https.yaml`, `deploy/Caddyfile` | HTTPS, with a certificate that renews itself |
| `deploy/systemd/` | The nightly backup |

Caddy in front of the stack and the timer have had less use than the rest. Steps 5 and 6 are their test, so do not skip them.

## 1. The server and the DNS

- Linux with Docker and Docker Compose, 2 cores, 2 GB of memory, and a disk for all content.
  Building the image needs more memory than running it: 4 GB is safer.
- Firewall: 22 from you, 80 and 443 (TCP), 443 (UDP), 4001 (TCP and UDP) from everybody. Nothing else.
- DNS of `kunai.example`: an `A` record with the server's IPv4 address, and an `AAAA` record only if
  the server has IPv6. Wait until `dig +short kunai.example` shows it: the certificate depends on it.

## 2. The code and the settings

```bash
sudo git clone https://github.com/tpae/kunai /opt/kunai && cd /opt/kunai
sudo cp deploy/server.env.example deploy/.env && sudo chmod 600 deploy/.env
sudo cp deploy/plans.example.toml deploy/plans.toml
```

Fill in `deploy/.env`: `KUNAI_DOMAIN`, `KUNAI_PUBLIC_URL`, `KUNAI_CONTACT_EMAIL`, and the backup's bucket and keys.

## 3. Build, check, start

As root, in `/opt/kunai`:

```bash
export KUNAI_COMPOSE="docker compose -f deploy/compose.yaml -f deploy/compose.https.yaml"
scripts/docker-build.sh
$KUNAI_COMPOSE up -d kubo
$KUNAI_COMPOSE run --rm --no-deps kunai check     # no FAIL; read every note
$KUNAI_COMPOSE up -d
curl -s http://127.0.0.1:8090/healthz | python3 -m json.tool
```

The last one says `"status": "ok"`, and after some minutes that the canary worked.

## 4. Let people in

Each person runs `KUNAI_INSTANCE=https://kunai.example kunai account` and sends you the ID it shows
(`k51…`). It is no secret. Then:

```bash
$KUNAI_COMPOSE exec kunai kunai-server plan set <account> free
```

They publish with `kunai publish --account`. Anybody can open a share link they are given.

## 5. Look at it from outside

From another network:

```bash
curl -s https://kunai.example/healthz                       # up, accepting_pins
curl -sI http://kunai.example/ | head -1                    # a redirect to https
curl -s -m 5 http://<the server's address>:8090/healthz   # must not answer
curl -s -m 5 http://<the server's address>:8080/healthz   # must not answer
```

- Publish a text, open its link in a private window, unpin it, and see the link refused.
- **The token is in no log.** With `<token>` from that link, this must print nothing:
  `$KUNAI_COMPOSE logs --no-color | grep -F '<token>'`
- **Addresses are told apart.** From one network open links that do not exist until the answer
  is 429. From a second network the answer must still be 404. Do it over IPv4 and IPv6. If the
  second gets 429 too, `KUNAI_TRUSTED_PROXIES` is wrong: stop and fix it.

## 6. Backups, before the first guest

`/etc/kunai/backup.env`, mode 600. The second address is of a monitor that tells you when a
request it expects every day does not come:

```
KUNAI_BACKUP_TO=s3://<bucket>/kunai
KUNAI_BACKUP_PING_URL=https://<monitor>/<check>
```

```bash
sudo cp deploy/systemd/kunai-backup.* /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now kunai-backup.timer
sudo systemctl start kunai-backup.service && systemctl status kunai-backup.service
```

It ended with `status=0/SUCCESS`, and the bucket has a `kunai.db`. Then
[restore it](restore.md) once on another machine.

Let the same monitor, or another one, ask for `https://kunai.example/healthz` every minute.

## 7. Before strangers

`accounts = "optional"` in the plans file and a restart open the instance to everybody. First: a contact
address that somebody reads, terms, [the way to handle a report](report.md),
[alerts](../self-hosting.md#alerts) that reach somebody, and a look at the
[known limitations](../threat-model.md#known-limitations). Once HTTPS has worked for some
weeks, raise `max-age` in the Caddyfile.

## The way back

`$KUNAI_COMPOSE down` stops everything and keeps the data. Never add `-v`: it deletes the volumes.
A new version: [docs/operations/upgrade.md](upgrade.md), with `$KUNAI_COMPOSE` in place of
`docker compose -f deploy/compose.yaml`.
