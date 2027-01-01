# Self-hosting kunai

One box runs `kunai-server` next to Kubo, with Docker Compose. Tested
offline only: the stack has not been run against the public
IPFS network.

Step by step: [put it on the internet](#put-it-on-the-internet-step-by-step), [upgrade](operations/upgrade.md),
[back up](operations/backup.md), [restore](operations/restore.md),
[handle a report](operations/report.md), [remove content](operations/removal.md),
[a leaked operator key](operations/operator-key.md), [a server compromise](operations/compromise.md).
This page has the reasons.

## What you need

- A Linux box with Docker and Docker Compose. The spec sizes it at 2 vCPU,
  2 GB RAM and a small SSD.
- A domain, and something to terminate TLS in front of kunai: a reverse
  proxy (Caddy, nginx) on the same box, or Cloudflare.
- Port 4001 open on TCP and UDP, so other IPFS nodes can fetch what you pin.

## Start it

```bash
git clone https://github.com/tpae/kunai && cd kunai
scripts/docker-build.sh
cp deploy/env.example deploy/.env
```

Edit `deploy/.env`: at least `KUNAI_PUBLIC_URL`, the URL people use to
reach the instance (`https://pin.example`). Its origin is part of every
signed command (unpin, share, unshare and the like): the server refuses a
command signed for another origin, so one seen here cannot be replayed at another instance. The web
client signs for the page's origin and the CLI for its `--instance` URL, so
both must be this public URL (any path or letter case; a default port may
be left out). Then:

```bash
docker compose -f deploy/compose.yaml up -d
```

Check it. The first command looks at the configuration, the data, the block store and
Kubo, and names what is wrong; it can also be run before the start (`up -d kubo`
first) or beside a running server, and it changes nothing. `serve` refuses the same wrong
settings, but waits for neither the store nor Kubo.

```bash
docker compose -f deploy/compose.yaml run --rm --no-deps kunai check
curl -s http://127.0.0.1:8080/healthz    # {"accepting_pins":true,"up":true}
curl -s http://127.0.0.1:8090/healthz    # the detail
```

The first is for everybody, and says no more than that. The second is the
operator's address (`KUNAI_OPERATOR_BIND`). It asks for no password, so keep it
on the machine or on a private network; compose publishes it on 127.0.0.1.
What follows is about the second.

`"status":"ok"` with `"kubo":"ok"` and `"blockstore":"ok"` means kunai reaches
Kubo and its block store.

Kubo works behind kunai, so publishing and removing go on when it is slow or
down. `/healthz` then still answers 200, with `"status":"degraded"` and
`"degraded":["kubo"]`, and shows what waits. Alert on that, and restart Kubo
rather than kunai. It answers 503 only when kunai cannot serve or cannot
accept writes: the block store does not answer, or the index takes no writes.

```json
"kubo_queue": { "depth": 3, "ipns": 1, "oldest_secs": 12 },
"purge_queue": { "depth": 24, "failed_before": 24, "oldest_secs": 90 }
```

- `kubo_queue.depth`: operations Kubo still has to do (`ipns` of them are
  IPNS puts), and the age of the oldest. If `oldest_secs` keeps growing
  while Kubo is up, look in kunai's log.
- `purge_queue`: URLs the CDN has still to be told to drop, how many of them
  it failed to take before, and the age of the oldest. They are kept in the
  index and sent again, at least every 5 minutes, until the CDN says yes.
  While `failed_before` is over 0, `degraded` names `purge`: removed content
  may still be served from the CDN's cache.

## Put it on the internet, step by step

`dc` stands for `docker compose -f deploy/compose.yaml`.

1. **A box** with Docker, 2 cores, 2 GB of memory for a start ([performance.md](performance.md#what-one-server-carries)
   has what it carries), and a disk for the index and, with local blocks, all content.
   Open 443 and 4001 (TCP and UDP). Nothing else: 8080 and 8090 stay on 127.0.0.1.
2. **Build and configure.**
   As in [Start it](#start-it), with `chmod 600 deploy/.env`.
   Set in `deploy/.env`: `KUNAI_PUBLIC_URL` (choose it well: it is part of signed
   commands and in every link), `KUNAI_CONTACT_EMAIL`, `KUNAI_TRUSTED_PROXIES` for the
   proxy you put in front, the block store, and the CDN's zone and token if there is one.
   Copy `plans.example.toml` and decide the limits for pins without an account
   ([plans.md](plans.md)).
3. **TLS.** Put a proxy or a CDN in front of 127.0.0.1:8080. Keep `/s/` out of its log
   and its cache. Follow [the CDN rule](#the-cdn-rule) for a public store.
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
   one [restore](operations/restore.md) on another machine.
8. **Watch it.** Point Prometheus at `127.0.0.1:8090/metrics`, and load `deploy/alerts.yml`, see
   [Metrics](#metrics). Read `kunai-server report list` daily.
9. **Write down, away from the box:** where the backups are and their key, who can reach
   the box, the CDN, the bucket, the DNS and the repository ([the list](operations/operator-key.md)).

## What is exposed

| Port | Where | What |
| --- | --- | --- |
| 8080 | `127.0.0.1` on the host (change with `KUNAI_HTTP_PORT`) | kunai's HTTP. Put TLS in front of it |
| 8090 | `127.0.0.1` on the host (change with `KUNAI_OPERATOR_PORT`) | The operator's address. Never put it on the internet |
| 4001 TCP and UDP | all interfaces | Kubo's swarm port, for IPFS peers |
| 5001 | `127.0.0.1` inside the stack only | Kubo's RPC. Never published |
| 8081 | `127.0.0.1` inside the stack only | Kubo's gateway. Never published |

kunai runs in Kubo's network namespace (`network_mode: service:kubo`), so
Kubo's RPC can listen on 127.0.0.1 and still be reachable by kunai. Nothing
else, including other containers, can reach it. `deploy/kubo-init/001-kunai.sh`
sets this on every start, together with what [the IPFS network](#the-ipfs-network)
needs.

kunai runs as uid 10001. Its data is in the `kunai` volume, and Kubo's is in
the `kubo` volume.

## The IPFS network

Kubo holds no content. It holds the records and root trees of each pin (a few
hundred bytes to a megabyte per version), announces those on the IPFS network,
and publishes the pins' IPNS records. A small disk is enough.

`deploy/kubo-init/001-kunai.sh` sets on every start:

| Kubo setting | Value | Why |
| --- | --- | --- |
| `Addresses.AppendAnnounce` | `/dns/<host>/tcp/443/https`, from `KUNAI_BLOCK_URL`, else `KUNAI_PUBLIC_URL` | Tells other nodes to fetch blocks from the block address |
| `Bitswap.ServerEnabled`, `Bitswap.Libp2pEnabled` | `false` | With Bitswap on, a node that is connected to this one asks it for content it does not have, and may never try the block address |
| `Provide.Strategy` | `pinned` | Announces records and roots, not every block |
| `Gateway.NoFetch` | `true` | Kubo's gateway fetches nothing |

What other nodes need from you:

- The block address is `https` on a public name, with a certificate they trust,
  and speaks **HTTP/2**. Kubo does not use an HTTP/1.1 address. It has no path:
  blocks are at `/ipfs/<cid>` of the host.
- Port 4001 is open, so that this node takes part in the DHT.
- They run Kubo 0.36 or newer, or another client that fetches over HTTPS.

If the address is missing or not `https`, the container's log says so, and
other nodes can resolve a pin's name but not fetch it. `scripts/stranger.sh`
runs the whole route on a private network with stock nodes.

Coming from an earlier version, start with an empty `kubo` volume and run
`resync-kubo`: an old one is full of blocks that nothing will remove. Removing
the volume changes the node's peer ID, which nothing depends on.

## Share links and the proxy's log

A share link's address holds its token, and whoever has the token can read
what the link covers. kunai logs the pattern of a route and never a path. A
proxy in front has its own log, so keep paths under `/s/` out of it:

- **Caddy** writes no access log unless you ask for one. If you do, skip these
  requests: `@share path /s/*` and `log_skip @share`.
- **nginx** logs every path by default. Add
  `location /s/ { access_log off; proxy_pass http://127.0.0.1:8080; }` with the
  same proxy headers as the rest, and keep `error_log` at `crit` for it.
- **Cloudflare** shows paths in its own analytics and in any Logpush job you
  set up. Leave `/s/` out of the job. Cloudflare terminates TLS, so it sees
  each request to a link, as any proxy does. `kunai get` and `git clone` never
  send the token.

## TLS and client addresses

Limits work per client address. Behind a proxy every request comes from the
proxy, so kunai has to be told which addresses are proxies. **By default it
trusts none**, and a header that names a client is ignored.

| Setting | Meaning |
| --- | --- |
| `KUNAI_TRUSTED_PROXIES` | Addresses and networks, separated by commas, whose word is taken: `127.0.0.1`, `10.0.0.0/8`, `2001:db8::/32`. The word `cloudflare` stands for Cloudflare's published networks, as they were when this version was made |
| `KUNAI_CLIENT_IP_HEADER` | The header they name the client in. Default: `X-Forwarded-For`, read from its end up to the first address that is no trusted proxy; or `CF-Connecting-IP` when only `cloudflare` is trusted |

A request from any other address is that address's own, whatever its headers say.
A header set without a trusted proxy stops the start, with a message.

- **A reverse proxy on the box:** `KUNAI_TRUSTED_PROXIES=127.0.0.1,::1`. In the
  shipped Compose file kunai sees the address of Docker's bridge instead, so name
  that network (`docker network inspect` shows it, often `172.16.0.0/12`). Caddy
  and nginx (`proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for`) add the
  client's address at the end, which is the part that is read.
- **Cloudflare's proxy, straight to the box:** `KUNAI_TRUSTED_PROXIES=cloudflare`.
  Also let the firewall admit only Cloudflare's networks: without that, anyone who
  finds the box's address goes around the CDN, though under their own address.
- **A Cloudflare tunnel** (`cloudflared` on the box): requests come from the
  tunnel, so trust its address and name the header:
  `KUNAI_TRUSTED_PROXIES=127.0.0.1` and `KUNAI_CLIENT_IP_HEADER=CF-Connecting-IP`.
- **Cloudflare, then a proxy of yours:** `KUNAI_TRUSTED_PROXIES=127.0.0.1,cloudflare`.

`KUNAI_TRUST_CLOUDFLARE=true`, of older versions, still means "take
`CF-Connecting-IP`", but now only from Cloudflare's networks or
`KUNAI_TRUSTED_PROXIES`. For purges, set `KUNAI_CF_ZONE` and `KUNAI_CF_TOKEN` (a
token with cache-purge permission).

A proxy keeps many connections open from one address. A trusted proxy's address is
not held to `KUNAI_MAX_CONNECTIONS_PER_IP`.

IPv6 clients are limited per /64 network, since one host usually holds a whole /64.

## Block store

The block store is the only copy of what people publish. Back it up (see
[Backups](#backups)). Kubo is not a copy of it.

The default is local disk, inside the `kunai` volume, and kunai-server hands
out the blocks itself. That suits a small instance. For large files, or many
readers, use R2 or another S3-compatible store: set `KUNAI_BLOCKSTORE=s3` and
the `KUNAI_S3_*` and `AWS_*` variables in `deploy/.env`. Use one bucket for one
instance and nothing else.

An object is named as an IPFS gateway names it, and carries the headers of
the answer (content type, `Cache-Control`, `Content-Disposition`):

| Object | What | Public |
| --- | --- | --- |
| `ipfs/<cid>` | One block: ciphertext, or a signed record | yes |
| `ipfs/bafkqaaa` | Nothing, 0 bytes: IPFS nodes ask for it to see whether a gateway answers | yes |
| `ipns/<pin id>` | A pin's signed IPNS record | yes |
| `removed/<pin id>/<n>`, `removed/<pin id>/all` | A note that a version or the whole pin was removed, for `reindex` and `restore`. It holds the word `instance` if the instance did it | **no** |
| `packs/<name>` | Up to 4 MiB of small blocks in one object (`KUNAI_PACKS`) | **no** |
| `meta/layout` | The version of this layout, a number | **no** |

### The store's public address

With `KUNAI_BLOCK_URL` set, clients (`kunai get`, git, the app) and IPFS nodes
read blocks from that address and not through kunai-server. Unset, the address
is the server's own (`KUNAI_PUBLIC_URL`), which needs nothing else.

```bash
KUNAI_BLOCK_URL=https://blocks.pin.example
```

It must be an origin of its own, with no path. A subdomain that serves nothing
else is best.

### The CDN rule

The rule in one line: **`GET` and `HEAD` for `/ipfs/*` and `/ipns/*` go to the
bucket under the same name, what the bucket does not have under `/ipfs/` goes to
kunai-server, and everything else is refused.** In full, whatever CDN is in front:

1. **Refuse every path that does not start with `/ipfs/` or `/ipns/`**, and
   every method but GET, HEAD and OPTIONS. This is what keeps `removed/` and a
   listing private.
2. **Ignore the query string when reading the bucket.** IPFS nodes ask for
   `/ipfs/<cid>?format=raw` and `/ipns/<pin>?format=ipns-record`; the object is
   the same.
3. **Cache what the object's `Cache-Control` allows:** a block for good, a
   record for its time to live. Do not raise either, and do not cache a 404 for
   more than a few seconds: a block may be asked for just before it is stored.
4. **An object that is not there is 404.** Some stores answer 403 to a reader
   who may not list the bucket (AWS S3 does). Turn that into 404 at the CDN.
   IPFS nodes stop using an address that keeps answering 403.
5. **What the bucket does not have under `/ipfs/`, ask kunai-server for**: the
   same path and query at `KUNAI_PUBLIC_URL`, and give its answer with its
   headers. Small blocks share objects (`packs/`), and only the server can cut
   one out. Cache a 200 as you would the bucket's; its 404, 410 and 451 as in 3.
   Do this for a bucket's 403 too, if it answers so for names it does not have.
   **Then set `KUNAI_PACKS=on`** and restart. Without this rule leave it as it is
   (`auto`): with `KUNAI_BLOCK_URL` set, every block is then an object of its own,
   which works and makes the first publish of a large repository several times
   slower. kunai's own clients ask the server by themselves; other IPFS nodes
   need the rule.
6. **Add `X-Content-Type-Options: nosniff`**, and
   `Access-Control-Allow-Origin: *` or the bucket's own CORS rule for GET and
   HEAD from any origin with the `Range` header. The app runs on another origin
   and needs it. Everything there is ciphertext or public by design.
7. **HTTPS with HTTP/2.** IPFS nodes use nothing else.
8. **Let kunai purge it** (below).

Then test it from outside, after the first pin is published:

```bash
docker compose -f deploy/compose.yaml exec kunai kunai-server check-block-url
```

It reads a block, and one from a pack if there is any, checks hash and headers, and tries what must not work: a
listing, a name outside `ipfs/` and `ipns/`. It exits 1 and says what is wrong
if anything is. Run it again after you change the CDN.

**R2 with a custom domain (unverified:** written from Cloudflare's
documentation, not tried on the real service**).** Connect the domain to the
bucket, leave the `r2.dev` address off, and in the zone:

- a WAF custom rule on that host: block unless the path starts with `/ipfs/` or
  `/ipns/`. R2 has no bucket policy, so without this rule `removed/` can be
  read by name;
- a cache rule on that host: eligible for cache, edge TTL from the origin's
  header. Without it Cloudflare caches by file extension, and blocks have none.
  Leave the cache key alone: kunai purges both spellings;
- a response header rule that sets `X-Content-Type-Options: nosniff`;
- the bucket's CORS policy: `GET` and `HEAD` from `*`, header `Range`.

**MinIO and stores with bucket policies.** `scripts/s3-bucket.py <endpoint>
<bucket>` makes a bucket and lets the public read `ipfs/*` and `ipns/*` by name,
and nothing else. The tests use it.

### Purging

Removing content deletes its blocks from the store first and then tells the
CDN to drop its copies. Two ways, and both may be set:

- **Cloudflare:** `KUNAI_CF_ZONE` and `KUNAI_CF_TOKEN` (a token with cache-purge
  permission).
- **Any other CDN:** `KUNAI_PURGE_HOOK=https://…`. kunai sends it `POST` with
  `{"urls": ["https://blocks.pin.example/ipfs/bafy…", …]}`, at most 1000 URLs at
  a time, and expects a 2xx answer. Give the hook an address only kunai can
  reach, or one with a secret in it: the address is not logged.

A purge that fails is logged and not tried again. The block is gone from the
store by then, but a copy at the edge can live until it is dropped.

## Cloudflare in front of kunai-server

**Unverified:** this section has not been tried against the real Cloudflare
service. kunai's side of it is tested (which responses are cacheable, and
the purge requests against a fake API); the rules below are what the
Cloudflare documentation describes, and the names in its dashboard change.

What kunai sends:

- **Ciphertext and signed records may be cached.** `/ipfs/<cid>` never changes
  and is `public, immutable`. `/ipns/<pin>` may be kept as long as the record
  says (5 minutes). `/api/v1/pins/<pin>` and `/api/v1/ipns/<pin>` are
  `public, max-age=5`. `/static/<build>/<file>`, the app's scripts and styles, is
  immutable.
- **Nothing decrypted is ever cached.** Every answer below `/s/`, whatever its
  status, is `no-store`, and so are the grant routes and a pin's own address.
- Only one spelling of a URL is ever `Cache-Control: public`: no query string,
  but for `?format=raw` under `/ipfs/` and `?format=ipns-record` under `/ipns/`,
  which are purged too. Pin IDs are lower-case base36 (`k51…`), CIDs lower-case
  base32 (`bafy…`, `bafk…`). Other spellings of an ID are refused with 400; any
  other query string or a percent-encoded path gets `no-store`.
- Purges name those URLs, so a purge reaches every cached copy only if the
  cache key is the URL as it is.

Rules to set in the zone (Caching → Cache Rules):

1. **Never cache share links.** Match: URI path starts with `/s/` or
   `/api/v1/grants`. Action: bypass cache. kunai already says `no-store`; this
   rule keeps any other rule in the zone from overriding it, so that a link that
   was turned off cannot live on at the edge.
2. **Cache extension-less URLs.** By default Cloudflare caches by file
   extension only, so `/ipfs/...` is never cached. Match: URI path starts with
   `/ipfs/`, `/ipns/`, `/api/v1/pins/`, `/api/v1/ipns/` or `/static/`. Action:
   eligible for cache; edge TTL "use cache-control header if present, bypass if
   not"; browser TTL "respect origin".

Leave the cache key alone: `/api/v1/pins/<pin>` answers differently with
`?before=` and `?limit=`, so a key that ignores the query string would mix up
its pages. Leave "Cache deception armor" and "Origin cache control" on.

Check that caching and purges work. `$PIN` is a pin's ID, and `$LINK` a share
link of it. The block is the pin's current head record, which a publish
replaces and purges:

```bash
HEAD=$(curl -s https://your.host/api/v1/pins/$PIN | sed -n 's/.*"head":"\([^"]*\)".*/\1/p')
curl -sD - -o /dev/null https://your.host/ipfs/$HEAD | grep -i -E '^(cf-cache-status|cache-control|age)'
curl -sD - -o /dev/null https://your.host/ipfs/$HEAD | grep -i '^cf-cache-status'
curl -sD - -o /dev/null "$LINK" | grep -i -E '^(cf-cache-status|cache-control)'
```

The second request should say `HIT`. The link should say `no-store`, and never
`HIT`. Then publish a new version of the pin, wait a minute, and ask for the
same block again: it should be 404. If it still says `HIT`, the purge did not
reach the cache entry: check `KUNAI_CF_ZONE`, the token's "Cache Purge"
permission, kunai's log (`cloudflare purge failed` warnings), and that the cache
key is the URL as written above. For a separate block address, do the same with
`https://blocks.your.host/ipfs/$HEAD`.

## Operator commands

Run these with `docker compose -f deploy/compose.yaml exec kunai kunai-server <command>`.

| Command | What it does |
| --- | --- |
| `deny <pin or CID> --reason "..."` | Stops serving it, refuses re-publishing, queues its removal from Kubo, and purges the CDN. Denying a pin deletes its share links, denying a version deletes the links to that version. You can only judge what someone shows you through a link: `/s/<token>` answers with the pin and version in the `kunai-pin` and `kunai-version` headers. Its blocks are deleted from the block store before the command ends, but for those another pin still uses |
| `allow <pin or CID>` | Takes a pin or CID off the denylist. The deny deleted the blocks, so restore them from a backup and run `resync-kubo` afterwards |
| `check` | Looks at the whole configuration, the data, the block store and Kubo, and names what is wrong. Ends with 1 if anything is |
| `app-manifest` | Prints the version and the SHA-256 of every file the web app is made of, as `/static/manifest.txt` serves it. `kunai check-app <your address>` compares what is served with a signed release ([releases.md](releases.md)) |
| `check-block-url [<url>]` | Tests the public block address from outside (see [The CDN rule](#the-cdn-rule)) |
| `denylist` | Lists denied targets and reasons |
| `remove <pin or version CID> --reason "..."` | Removes it for good, as its owner could. Whoever opens its address or a link to it reads that the instance removed it; so does its owner |
| `removals` | The log of everything removed: when, by whom (owner, operator, lifetime), what, whose and why. It only grows |
| `report list` | The reports people sent from `/report`, with the link and the reason |
| `report open <n> [--to <dir>]` | Shows what a reported link shows, with the token in the report and nothing else, and saves the files to `<dir>` |
| `report close <n>` | Deletes a report, and with it the link's token |
| `block <pin or account> --reason "..."`, `unblock`, `blocked` | A blocked key publishes nothing and makes no links. Blocking an account blocks its pins. What is there stays |
| `owned <pin or account>` | Every pin claimed to the same account. A pin without an account shows only itself: nothing on the server ties such pins together |
| `backup <dir or s3://bucket/prefix> [--keep <n>]`, `restore <the same>` | See [Backups](#backups) |
| `fsck [--read] [--repair]` | Whether the index and the block store agree. See [Checking](#checking-what-is-stored) |
| `reindex`, `resync-kubo` | Recovery. See below |

Every option is listed by `kunai-server --help`. Each one also has an
environment variable, and the defaults suit one small box. Limits that
protect the server:

| Variable | Default | What |
| --- | --- | --- |
| `KUNAI_RATE_IP_BURST` / `_PER_MIN` | 60 / 60 | Writes per client address (per /64 for IPv6). A change to a pin is followed by up to three to the account pin |
| `KUNAI_RATE_PIN_BURST` / `_PER_MIN` | 20 / 12 | Writes per pin key |
| `KUNAI_RATE_IP_BYTES_BURST` / `_PER_MIN` | 16 MiB / 4 MiB | Bytes written per client address |
| `KUNAI_RATE_PIN_BYTES_BURST` / `_PER_MIN` | 8 MiB / 2 MiB | Bytes written per pin key |
| `KUNAI_RATE_IP_UPLOAD_BURST` / `_PER_HOUR` | 2 GiB / 1 GiB | Bytes of blocks uploaded per client address, in bytes; on top of the budget of the pin's plan. Raise both for large files |
| `KUNAI_PLANS` | the shipped plans | The file with this instance's plans (see [plans.md](plans.md)) |
| `KUNAI_STAGED_TTL_SECS` | 86400 | How long uploaded blocks wait for their publish. An interrupted upload can be resumed for this long |
| `KUNAI_RATE_LINK_BURST` / `_PER_MIN` | 300 / 300 | Requests that use a share link, per client address |
| `KUNAI_WAIT_MAX` | 50 | The longest that a request may wait for a new version, in seconds. A proxy in front has to allow a little more. 0: nothing waits |
| `KUNAI_WAITS_PER_LINK` / `KUNAI_WAITS_PER_IP` | 64 / 64 | Requests that wait at one time, for one link and from one client address. More get 429 |
| `KUNAI_CALENDARS` | the four public ones | [Timestamps](protocol.md#timestamps): the OpenTimestamps calendars that this instance sends hashes to and takes proofs of, separated by commas; two at least. `off`: it sends nothing, and still takes proofs of the public ones |
| `KUNAI_BITCOIN_SOURCES` | `https://blockstream.info/api,https://mempool.space/api` | Block explorers with that interface, for block headers. Two at least, or one beside a node |
| `KUNAI_BITCOIN_NODE` | none | Your own node, as `http://user:password@host:8332`. It counts as a source |
| `KUNAI_STAMP_PAUSE_SECS` | 1800 | The first pause before a calendar is asked again about a pending proof. Each is twice as long, up to a day |
| `KUNAI_RATE_PIN_STAMPS_PER_HOUR` / `KUNAI_RATE_IP_STAMPS_PER_HOUR` | 12 / 60 | Versions stamped and proofs uploaded, for one pin and from one client address |
| `KUNAI_WAITS` | half of `KUNAI_MAX_CONNECTIONS` | Requests that wait at one time, in all. Each keeps a connection open |
| `KUNAI_RATE_LINK_MISS_BURST` / `_PER_MIN` | 30 / 10 | Links that do not work, per client address. Over it, all links are refused for that address with 429 |
| `KUNAI_RATE_REPORTS_PER_HOUR` | 10 | Reports per client address |
| `KUNAI_LINK_MAX_BYTES` | 1 GiB | A file or folder larger than this is not read out through a share link's own address: it answers with the `kunai get` command that fetches it |
| `KUNAI_GRANT_SWEEP_SECS` | 60 | How often ended share links are deleted. One that ended is refused, and deleted, before that too |
| `KUNAI_DISK_HIGH_WATER_PCT` | 90 | Refuse new pins (507, `instance_full`) while the data directory's disk is fuller than this, as `df` counts it: space the server may never use is not taken. Updates to existing pins are still accepted. The operator's `/healthz` shows `disk.used_pct` |
| `KUNAI_MAX_VERSIONS` | 1000000 | Versions per pin, whatever its plan says |
| `KUNAI_HEADER_TIMEOUT_SECS` | 15 | Time a client has to send request headers |
| `KUNAI_REQUEST_TIMEOUT_SECS` | 60 | Time for a whole request, body included |
| `KUNAI_MAX_STREAMS` | 64 | CAR streams running at once, uploads included; a quarter of them per address |
| `KUNAI_UPLOAD_BUFFER_MIB` | 192 | MiB of blocks that all uploaded streams together hold in memory before they are stored; a stream that finds none left stores what it has and waits |
| `KUNAI_STREAM_IDLE_SECS` | 30 | A stream on which nothing moves for this long is ended |
| `KUNAI_STREAM_TIMEOUT_SECS` | 1800 | Time for one uploaded stream |
| `KUNAI_MAX_BATCH_VERSIONS` | 1000 | Versions one batch publish may hold |
| `KUNAI_STORE_TIMEOUT_SECS` | 10 | Time for one read or write in a bucket, retries included. See [durability.md](durability.md) |
| `KUNAI_PACKS` | `auto` | Whether small blocks that arrive together are stored as one object: `on`, `off`, or `auto`, which is on with a bucket that only kunai-server reads. With `KUNAI_BLOCK_URL` set, turn it on once the CDN has [rule 5](#the-cdn-rule) |
| `KUNAI_CANARY_SECS` | 0 (off) | Seconds between two runs of [the canary](#the-canary) |
| `KUNAI_SAMPLE_BLOCKS`, `KUNAI_SAMPLE_SECS` | 1000, 3600 | How much of [the index is compared with the store](#the-index-against-the-store), and how often. 0 blocks: nothing |
| `KUNAI_WORK_BITS` | 0 (off) | [Proof of work](#a-flood-from-many-addresses) for pins without an account |
| `KUNAI_OPERATOR_BIND` | none | An address for the operator alone, such as `127.0.0.1:8090`: health in detail, and metrics. It has no password |
| `KUNAI_LOG_FORMAT` | `text` | `json` writes one JSON object a line |
| `KUNAI_CONTACT_EMAIL` | none | Who to write to about the instance, shown on its About page |
| `KUNAI_OFFICIAL` | none | The file that names this instance's official pins (see [Official pins](#official-pins)) |
| `KUNAI_INSTALL_COMMAND` | the README's | The command the app shows for installing the CLI and the git helper |
| `KUNAI_STATS` | off | `true` adds `GET /api/v1/stats`: request counts, times, bytes of request and answer bodies, and Kubo calls, for benchmarks. It is public, so leave it off on a real instance |
| `KUNAI_MAX_CONNECTIONS` | 1024 | Open connections. More are closed on accept |
| `KUNAI_KUBO_WRITE_TIMEOUT_SECS` | 15 | First time limit of a Kubo call in the background; each retry gets twice as long. No request waits for these calls |

A block is capped at 1 MiB, and a pin of one text is one block. That cap is
fixed in `kunai-core`. A folder may hold any files, within the pin's plan.

A pin may have as many share links at a time as its plan says
(`grants_per_pin`, see [plans.md](plans.md)).

## IPNS republishing

DHT nodes drop IPNS records after 48 hours, so kunai puts every live pin's
record again each cycle. Puts run in parallel, stalest first (records never
put, then by the time of their last successful put).

| Variable | Default | What |
| --- | --- | --- |
| `KUNAI_REPUBLISH_SECS` | 43200 | Pause between the end of one cycle and the start of the next |
| `KUNAI_REPUBLISH_CONCURRENCY` | 32 | Puts in flight at once |
| `KUNAI_REPUBLISH_PUT_TIMEOUT_SECS` | 120 | Give up on one put (it goes first next cycle) |
| `KUNAI_REPUBLISH_WARN_SECS` | 86400 | Log a warning when a cycle takes longer |

A cycle takes about pins × seconds-per-put ÷ concurrency. At 30 s a put and
32 in flight, that is about 92,000 pins in 24 hours. These put times are
guesses: none were measured on the public DHT (`scripts/ipns-measure.sh`
measures them on your server). The operator's `/healthz` reports the last cycle and the
stalest record:

```json
"ipns": { "last_cycle_secs": 812.4, "last_cycle_finished": 1766300000, "last_cycle_ok": 5120,
          "last_cycle_failed": 3, "last_cycle_over_budget": false,
          "oldest_unpublished_secs": 43890, "never_published": 0 }
```

Watch `oldest_unpublished_secs`: past 172800 (48 hours) some records have
expired from the DHT, and those pins resolve only through kunai and through
Kubo's own copy. Raise `KUNAI_REPUBLISH_CONCURRENCY` if
`last_cycle_over_budget` is true.

## Removing content

`remove` takes a pin or a version away for good. `deny` does the same to its blocks, can
name any block, and can be lifted with `allow`. Both write to the log that `removals`
shows, and work beside the running server.

When someone unpins a version or a pin, or you `remove` or `deny` one:

- **It is gone from the instance at once.** Its blocks are refused as soon as
  the request or the command has answered. Removing or denying a pin deletes its
  share links; removing or denying one version deletes the links to that
  version.
- **The block address stops serving it at once**, also when that is the store's
  own public address: the blocks are deleted from the store before the answer
  is sent. A removal that takes longer than 20 seconds is finished in the
  background; the server refuses the blocks meanwhile.
- **The CDN** is then asked to purge its copies (see [Purging](#purging)).
  Without `KUNAI_CF_ZONE` or `KUNAI_PURGE_HOOK` they live on until they expire,
  which for a block is a year.
- **Kubo never had the content.** It has the pin's records and root trees, and
  is told to drop those in the background: within seconds, or once it is back
  if it is down.
- **What others have is outside kunai's control.** Copies that other nodes,
  gateways, caches or people have already fetched stay where they are. So do the
  provider records on the IPFS network that say your node had the
  content, until they expire.

Keep the Kubo node for kunai alone, and leave its `--enable-gc` off: there is
nothing for it to collect.

## Official pins

An instance can name pins as its own: a welcome page, the CLI guide, About, or
any other pin of yours. They are listed for visitors who are not signed in and
carry an "Official" badge. Only the file that `KUNAI_OFFICIAL` names gives the
badge. For each pin the file also has a share link with no end, by which
visitors read it.

On the machine that holds your key, not on the server, with `kunai` and
`kunai-server` on the path and the server's own settings for the text:

```bash
KUNAI_PUBLIC_URL=https://pin.example KUNAI_CONTACT_EMAIL=abuse@pin.example scripts/official-pins.sh official.toml
```

Copy `official.toml` to the server, set `KUNAI_OFFICIAL` to its path (with
Compose, mount the file into the `kunai` container) and restart kunai. Run the
script again after an upgrade that changes the guides: changed guides get a new
version of the same pin. Pins you added to the file by hand are kept: such an
entry needs a `name`, the `pin`'s ID and a `link`, which
`kunai share <pin> --expires never` makes. A restore from a backup drops share
links, these too, unless you pass `--keep-grants`: put new ones in the file.

Without `KUNAI_OFFICIAL`, `/welcome`, `/cli` and `/about` show the text that
comes with the server.

## Logs

kunai logs one line per request: the method, the pattern of the route (such
as `/s/{*rest}`, never the path itself), the status and the time taken. So a
share link's token never reaches the log, even when it is pasted into the
wrong address. The server never receives seeds or pin keys. It can read a pin
only while a share link for it exists and only during a request that uses the
link, and it neither logs nor stores the token or an opened key.

`RUST_LOG` sets the level for kunai itself. Libraries stay at `info` at most,
because below that they write out what they handle.

No client address is logged, at any level, and there is no setting that turns it on. A
test asks every route with every secret and looks for each in the log (`tests/check.rs`).

`KUNAI_LOG_FORMAT=json` writes one JSON object a line, for a program to read. A request
is then `{"timestamp":…,"level":"INFO","target":"kunai_server::headers","fields":{"message":"request",
"method":"GET","route":"/s/{*rest}","query":false,"status":200,"ms":3}}`.

## Metrics

`http://127.0.0.1:8090/metrics`, at the operator's address, is in the form that Prometheus reads:

| Metric | What |
| --- | --- |
| `kunai_up`, `kunai_accepting_pins`, `kunai_kubo_up` | 1 or 0 |
| `kunai_waits` | Requests that wait for a new version now |
| `kunai_waits_total{result}` | Those that ended: `changed`, `time` (nothing new), `ended` (the link did), `stopped` (the server did), `left` (the client did), `refused` (over a cap) |
| `kunai_link_keys_total` | Keys that share links gave the server, each for one request. A 304 and a wait add none |
| `kunai_requests_total{method,route,status}` | Requests. The route is its pattern. Status 0: it ended without an answer |
| `kunai_request_seconds{method,route}` | A histogram of the time until the answer began |
| `kunai_received_bytes_total`, `kunai_sent_bytes_total` | Bytes of bodies |
| `kunai_connections`, `kunai_connections_refused_total` | Open now; closed at once because there were too many |
| `kunai_queue_depth{queue}` | `kubo`, `purge`, `release` (versions whose blocks are to be let go), `delete` (blocks to delete), `reports` |
| `kunai_queue_oldest_seconds{queue}` | Age of the oldest entry for Kubo and the CDN |
| `kunai_packs`, `kunai_packs_oldest_seconds` | Objects in the store that hold many small blocks, and how long the oldest removed block has still been in one. It is out within an hour; an alert fires after that |
| `kunai_index_commits_total`, `kunai_index_flushes_total` | Transactions on the index, and the flushes that brought them to the disk. Publishes that arrive together share a transaction (one had 17 of them, with 64 clients), and transactions share flushes |
| `kunai_store_operations_total{op}`, `kunai_store_errors_total{op}`, `kunai_store_answers` | The block store. The last is 0 while it does not answer and nothing is asked of it |
| `kunai_limit_hits_total{limit}` | Requests refused with 413, 429 or 507, by reason |
| `kunai_removals{by}` | The log of removals: `owner`, `operator`, `lifetime` |
| `kunai_unclaimed_pins`, `kunai_unclaimed_bytes` | What belongs to no account |
| `kunai_ipns_oldest_seconds`, `kunai_ipns_never_published` | Republishing |
| `kunai_kubo_calls_total{rpc}`, `kunai_kubo_seconds_total{rpc}` | Kubo's RPC |
| `kunai_disk_used_ratio`, `kunai_resident_memory_bytes`, `kunai_panics_total` | The process |

No label names a pin, a link, a person or an address. Counters start at 0 when the server does. With
millions of entries in Kubo's queue a scrape counts them for a second or so; scrape once a minute.

### Alerts

[`deploy/alerts.yml`](../deploy/alerts.yml) has the rules: the instance is down or refuses pins, its
store does not answer, queues that stand still, a panic, and everything below. Give it to Prometheus
as a rule file, with the operator's address as the job `kunai` and, if you use the replica, its metrics as `litestream`:

```yaml
rule_files: [alerts.yml]
scrape_configs:
  - { job_name: kunai, scrape_interval: 60s, static_configs: [{ targets: ["127.0.0.1:8090"] }] }
  - { job_name: litestream, scrape_interval: 60s, static_configs: [{ targets: ["127.0.0.1:8091"] }] }
```

`deploy/alerts.test.yml` says of each what makes it fire and what does not. `scripts/alerts-test.sh` runs that, and
loads the rules into a real Prometheus with a server behind it.

### The canary

With `KUNAI_CANARY_SECS=300` the server does to itself, every five minutes, what people do with it: it publishes a
small pin, makes a share link, reads the pin through it and from the block address (`KUNAI_BLOCK_URL`, if there is one),
re-keys it, unpins it, and checks after each step that it had the effect it should, also that the old link and the
block are gone. The key is made for the run and is only in memory. It counts against no limit, is not sent to Kubo, and leaves nothing: no
row, no block, no entry among the removals. What it says:

| Metric | What |
| --- | --- |
| `kunai_canary_ok_timestamp_seconds` | When all steps last worked |
| `kunai_canary_step_ok{step}`, `kunai_canary_step_seconds{step}` | The last run: `publish`, `share`, `link`, `block`, `rekey`, `unpin` |
| `kunai_canary_runs_total{result}` | `ok`, `failed` |

`/healthz` at the operator's address has the same, with the reason in words, and is `degraded` after a run that failed.

**What it does not see:** its requests start behind the server's sockets. A wrong DNS entry, certificate or
proxy is for a monitor outside to find; let one ask for the public `/healthz`.

### The index against the store

Each hour the server compares 1,000 blocks of the index with the store (there, and of the right size; one in 20 is read and
hashed) and 100 pins' signed records, and goes on from there the next hour. What disagrees is
looked at again each time and counted until it is right. An index of a million blocks is seen once in six weeks: raise
`KUNAI_SAMPLE_BLOCKS` if that is too slow. `fsck` looks at everything, and is what repairs.

| Metric | What |
| --- | --- |
| `kunai_sample_disagreements` | Blocks and records the index has and the store has not, or otherwise. Anything but 0 needs `fsck` |
| `kunai_sample_looked_at_total`, `kunai_sample_timestamp_seconds` | How many, and when last |

### A flood from many addresses

Limits per address do nothing against ten thousand addresses. Before you ask everybody for an account,
`KUNAI_WORK_BITS=18` asks each device for a little computing: SHA-256 with that many leading zero bits, once an hour for each pin that has
no account, and for the first pin of a new account. Nobody else is asked anything; it all happens between the
client and your server. The app and the CLI do it by themselves and say so if it takes long; a CLI from before this answers with an error. Pins with an
account, readers, share links and unpins are not asked. `kunai_work_total{result}` counts writes that came with it (`done`) and
without (`asked`).

Each bit doubles it. Measured in Chromium with its processor slowed down as its developer tools do for a phone, which is an emulation and no phone; averages, and
one pin in twenty takes three times as long:

| Bits | This computer | A mid-range phone (4x slower) | A slow phone (6x slower) |
| ---: | ---: | ---: | ---: |
| 16 | 0.04 s | 0.2 s | 0.3 s |
| 18 | 0.2 s | 0.6 s | 1.2 s |
| 20 | 0.6 s | 2.6 s | 4.8 s |
| 22 | 2.4 s | 10 s | 19 s |

It makes a flood dearer and does not stop one: a rented machine with a graphics card is thousands of times faster than a phone. What
it stops is a script that costs nothing to run.

## Backups

**What must be backed up.** The index database (`/data/kunai.db`) is the only
copy of three things:
- share links: without them every link is dead, and owners make new ones;
- passkey keychains: losing one means an author cannot restore their key on
  a new device with their passkey;
- the denylist.

Pins and versions in it can be rebuilt from the block store. With local
storage, the block store (`/data/store`) holds the only copy of each block
apart from Kubo's.

Both parts have to be from the same moment, so `kunai-server backup` takes
them together.

```bash
scripts/backup.sh /srv/kunai-backup              # a directory
scripts/backup.sh s3://my-backups/kunai          # any S3-compatible bucket
```

Both work whether the block store is a directory or a bucket. Run one every
night, off the box or into a directory that is copied off it (restic, rsync).
The server keeps running. Blocks never change, so only new ones are copied. The
script ends with 1, and `BACKUP.txt` and the output say so, if a block that a pin
needs is not in the store.

What it writes, in order: every block that the index names, each checked against
its CID; notes of what was removed; each pin's signed IPNS record; and last a
snapshot of the index (`kunai.db`). A run that is cut short leaves the backup
before it usable. The last 7 snapshots are kept (`--keep`), older ones under
`older/`, and a block goes when no snapshot that is kept names it: **what you
remove from the instance leaves a nightly backup after a week.** If the law gives
you less time, use a smaller `--keep`.

For a bucket, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and
`KUNAI_S3_ENDPOINT` are used, as for the block store. Give the backup its own
key if you can, in `KUNAI_BACKUP_ACCESS_KEY_ID`, `KUNAI_BACKUP_SECRET_ACCESS_KEY` and
`KUNAI_BACKUP_S3_ENDPOINT`, and turn on object versioning or a lock on that bucket:
somebody who has taken over the server can use every key it has. Never make that
bucket public.

A backup holds no key that opens a pin: pins are ciphertext in it, and the keys
behind share links are wrapped by tokens the server does not have. Reports, which
do hold tokens, are left out. But someone with a backup *and* a link can use the
link for as long as they keep both, even after it was turned off, so treat backups
as you would the pins.

### Restoring

```bash
scripts/restore.sh /srv/kunai-backup             # or s3://…; --force if an index is there
```

The script stops the server, restores, runs `fsck`, gives Kubo its records again
and starts the server. Every block is checked against its CID and every record's
signature before it is written, and the index is replaced last. If it is cut short,
run it again.

**If the block store is lost too**, the instance is as it was at the backup:

| Done after the backup | After the restore | What the person sees |
| --- | --- | --- |
| A new pin | Lost | `/p/<pin>` says 403 private, as for any unknown pin; the API and the CLI say 404. Its owner can publish the text again, if they have it |
| A new version | Lost | A CLI that saw it refuses the older one: "rollback … if the instance was restored from a backup and you accept that versions after sequence N are lost on it, run the command again with --accept-rollback". A device that never saw it shows the older version as the newest and cannot know better. git and `kunai update` refuse in the same way |
| A pin or version removed | **It is back** | Its owner has to unpin it again. What the instance removed, look up in the log of removals (`kunai-server removals`; keep a copy of it) |
| A link made or turned off | All links are dead | Links are never restored, since one that was turned off would work again. Owners make new ones |
| A pin linked to an account, a passkey added, a plan set, a key blocked | As at the backup | Done again |

`--keep-grants` keeps the links, for a move to another box where nothing happened
since the backup.

**If the block store is still there** (a bucket survives the box), `restore`
takes from it what is newer than the backup: pins and versions published since are
in the index again, and what was removed since stays removed. Only links, keychains,
claims and plans go back. `--exact` turns this off.

A backup from an older kunai-server is brought up to date as it is restored.
`--index <file>` takes one of the snapshots under `older/`.

`tests/data.rs` runs this drill with a local store and with S3, and
`scripts/compose-test.sh` runs both scripts on the real stack. Run it yourself
too, on a second machine, before you need it.

### Losing the disk loses seconds

A nightly backup can be a day old. [Litestream](https://litestream.io) can copy the
index to a bucket as it changes. It is off by default, runs beside the server and
needs nothing from it:

```bash
# deploy/.env
COMPOSE_PROFILES=replica
KUNAI_REPLICA_BUCKET=kunai-index          # not the bucket of the blocks: that one is public
KUNAI_REPLICA_PATH=index
KUNAI_REPLICA_ENDPOINT=https://<account>.r2.cloudflarestorage.com
KUNAI_REPLICA_ACCESS_KEY_ID=
KUNAI_REPLICA_SECRET_ACCESS_KEY=
```

**It is worth something only if the blocks are in a bucket too**
(`KUNAI_BLOCKSTORE=s3`). It copies the index alone; with local blocks the content is
as old as the last backup, and `restore --replica` refuses an empty store.

After the disk is lost, on the new one, with the same `deploy/.env`:

```bash
scripts/restore.sh --replica
```

| Done in the last seconds before the loss | Afterwards |
| --- | --- |
| A pin or version published; a pin or version removed | As it was: the bucket with the blocks knows |
| A share link made | 404. Its owner makes it again |
| **A share link turned off** | **Works again.** Its owner has to turn it off again: tell your users the time of the loss |
| A pin linked to an account, a passkey added or removed, a plan set, a key blocked | Done again |

In the drill (`tests/replica.rs`: the disk destroyed under load, against MinIO on the
same machine) 0.4 to 0.5 seconds of links were lost, and no pin. Over a real network
it is that and the time of an upload; `sync-interval` is a second.

Keep the nightly backup. A replica follows every mistake within a second, and goes
back 24 hours at most (`litestream restore -timestamp`). It is as sensitive as the
index, and what was deleted from the index stays in it for those 24 hours. A server
beside a replica also cannot empty SQLite's log at each removal, so the bytes of
a link that was turned off stay in `kunai.db-wal` until the log starts over.

## Checking what is stored

```bash
docker compose -f deploy/compose.yaml exec kunai kunai-server fsck
```

compares the index with the block store and with itself, prints what disagrees and
ends with 1 if anything does. `--read` also reads and hashes every block and checks the signature of every record, which
finds rot and takes as long as reading the whole store. Beside a running server it
only looks, and what is being published at that moment can show up.

With the server stopped, `--repair` sets right what follows from the rest:

| Reported | `--repair` |
| --- | --- |
| Blocks that nothing names; unfinished files; uploads without their block | Removes them |
| Wrong counts, sizes and sums | Counts again from the live versions |
| A signed record that is not the index's | Writes the index's. Such a publish was cut short and its author was not told that it worked |
| Signed records of removed pins; denied blocks in the store | Deletes them |
| Removals the store does not know | Writes the note |
| Share links without a pin | Deletes them |
| **Missing or damaged blocks** | Cannot: `restore` from a backup puts them back |
| Pins only in the store; a newest version that is another | Cannot: run `reindex` |
| Removals that were cut short | Cannot: the removal has to be made again |

## Stopping

On SIGTERM or SIGINT the server takes no new requests, gives those under way
`KUNAI_SHUTDOWN_SECS` (25), finishes every write that has begun, and ends with 0.
A second signal ends it at once. After a power cut or `kill -9`, what was answered
is there; at worst blocks are left that nothing names, which `fsck --repair` removes.
With local blocks every write waits for the disk (`KUNAI_STORE_FSYNC`).

## Recovery without a backup

| Lost | Command | Comes back | Does not come back |
| --- | --- | --- | --- |
| Index database | `reindex` | Pins and versions, and that something was removed, from the block store | Share links, keychains, denylist, account plans and claims |
| Block store | none | Nothing. It is the only copy of the content, so back it up. (A block that some other IPFS node fetched can be read from there, by whoever has the key) | Every block |
| Kubo datastore | `resync-kubo` | Every record, tree root and IPNS record, from the block store | Nothing |

## Upgrading

```bash
git pull
scripts/docker-build.sh
docker compose -f deploy/compose.yaml up -d
```

Back up first; [the runbook](operations/upgrade.md) has every step and the way back. The index and the block store carry a version each
(`PRAGMA user_version`, `meta/layout`). A newer kunai-server brings both up to date
when it starts, one step at a time, and can be stopped or killed while it does: the
next start goes on. An older kunai-server refuses data from a newer one, so going back
means restoring the backup. Commands run beside an old server that is still running
refuse to migrate under it.

**From a kunai before protocol 2.** Protocol 2 encrypts every pin and has other
keys, records and pin IDs. It does not read or convert the pins of protocol 1:
kunai-server refuses to start on their index, says so, and changes nothing.
Start with an empty `KUNAI_DATA` directory (with Compose, new `kunai` and `kubo`
volumes) and an empty block store, and publish again. Key files and passkeys stay
valid, but they make new pins. Keep the old volumes, or a backup of them, for as
long as somebody needs what is in them: only the old version reads them.
