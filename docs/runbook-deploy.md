# Runbook: put an instance on the internet

The reasons behind each step are in [self-hosting.md](self-hosting.md). `dc` stands for
`docker compose -f deploy/compose.yaml`.

1. **A box** with Docker, 2 cores, 2 GB of memory for a start ([scaling.md](scaling.md)
   has what it carries), and a disk for the index and, with local blocks, all content.
   Open 443 and 4001 (TCP and UDP). Nothing else: 8080 and 8090 stay on 127.0.0.1.
2. **Build and configure.**
   ```bash
   git clone https://github.com/tpae/kunai && cd kunai
   scripts/docker-build.sh
   cp deploy/env.example deploy/.env && chmod 600 deploy/.env
   ```
   Set in `deploy/.env`: `KUNAI_PUBLIC_URL` (choose it well: it is part of signed
   commands and in every link), `KUNAI_CONTACT_EMAIL`, `KUNAI_TRUSTED_PROXIES` for the
   proxy you put in front, the block store, and the CDN's zone and token if there is one.
   Copy `plans.example.toml` and decide the limits for pins without an account
   ([plans.md](plans.md)).
3. **TLS.** Put a proxy or a CDN in front of 127.0.0.1:8080. Keep `/s/` out of its log
   and its cache. Follow [the CDN rule](self-hosting.md#the-cdn-rule) for a public store.
4. **Check, then start.**
   ```bash
   dc up -d kubo
   dc run --rm kunai check          # no FAIL; read every note
   dc up -d
   curl -s http://127.0.0.1:8090/healthz | python3 -m json.tool
   ```
5. **Look at it from outside**, from another network:
   ```bash
   curl -s https://pins.example.org/healthz                 # up, accepting_pins
   dc exec kunai kunai-server check-block-url               # on the box
   curl -s -m 5 http://<the box's address>:8090/healthz     # must not answer
   ```
   Publish a text in the browser, open its link in a private window, unpin it, and see
   the link refused and `https://<block address>/ipfs/<cid>` gone. That is the one test
   that shows the cache rules are right.
6. **See that addresses are told apart.** From two networks, open 40 links that do not
   exist from the first one until it gets 429. The second must still get 404. If it gets
   429 too, `KUNAI_TRUSTED_PROXIES` is wrong.
7. **Backups** before the first stranger: a nightly `scripts/backup.sh`, off the box, and
   one [restore](runbook-restore.md) on another machine.
8. **Watch it.** Point Prometheus at `127.0.0.1:8090/metrics`, and load `deploy/alerts.yml`, see
   [self-hosting.md](self-hosting.md#metrics). Read `kunai-server report list` daily.
9. **Write down, away from the box:** where the backups are and their key, who can reach
   the box, the CDN, the bucket, the DNS and the repository ([the list](runbook-operator-key.md)).
