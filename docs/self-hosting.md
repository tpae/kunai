# Self-hosting kunai

One box runs `kunai-server` next to Kubo, with Docker Compose. Tested
offline only (see REPORT.md): the stack has not been run against the public
IPFS network.

## What you need

- A Linux box with Docker and Docker Compose. The spec sizes it at 2 vCPU,
  2 GB RAM and a small SSD.
- A domain, and something to terminate TLS in front of kunai: a reverse
  proxy (Caddy, nginx) on the same box, or Cloudflare.
- Port 4001 open on TCP and UDP, so other IPFS nodes can fetch what you pin.

## Start it

```bash
git clone <this repository> kunai && cd kunai
scripts/docker-build.sh
cp deploy/env.example deploy/.env
```

Edit `deploy/.env`: at least `KUNAI_PUBLIC_URL`. Then:

```bash
docker compose -f deploy/compose.yaml up -d
```

Check it:

```bash
curl -s http://127.0.0.1:8080/healthz
```

`{"ok":true,"kubo":"ok","blockstore":"ok"}` means kunai reaches Kubo and its
block store.

## What is exposed

| Port | Where | What |
| --- | --- | --- |
| 8080 | `127.0.0.1` on the host (change with `KUNAI_HTTP_PORT`) | kunai's HTTP. Put TLS in front of it |
| 4001 TCP and UDP | all interfaces | Kubo's swarm port, for IPFS peers |
| 5001 | `127.0.0.1` inside the stack only | Kubo's RPC. Never published |
| 8081 | `127.0.0.1` inside the stack only | Kubo's gateway. Never published |

kunai runs in Kubo's network namespace (`network_mode: service:kubo`), so
Kubo's RPC can listen on 127.0.0.1 and still be reachable by kunai. Nothing
else, including other containers, can reach it. `deploy/kubo-init/001-kunai.sh`
sets this on every start. It also sets the provide strategy to pinned content
and stops Kubo's gateway from fetching anything it does not already have.

kunai runs as uid 10001. Its data is in the `kunai` volume, and Kubo's is in
the `kubo` volume.

## TLS and client addresses

Write limits work per client address. Behind a proxy, every request seems to
come from the proxy, so tell kunai which header holds the real address.

- **A reverse proxy on the box:** have it overwrite `X-Real-IP` with the
  client address, and set `KUNAI_CLIENT_IP_HEADER=X-Real-IP`. Caddy does this
  with `header_up X-Real-IP {remote_host}`. Only do this while kunai's port is
  reachable through the proxy alone, which is the default `127.0.0.1` binding.
  Otherwise clients could set the header themselves.
- **Cloudflare:** set `KUNAI_TRUST_CLOUDFLARE=true`, and only accept
  connections from Cloudflare (a tunnel, or a firewall that allows only
  Cloudflare's address ranges). Set `KUNAI_CF_ZONE` and `KUNAI_CF_TOKEN` (a
  token with cache-purge permission) so publishes, removals and the denylist
  purge cached URLs.

IPv6 clients are limited per /64 network, since one host usually holds a whole /64.

## Block store

The default is local disk, inside the `kunai` volume. To use R2 or another
S3-compatible store, set `KUNAI_BLOCKSTORE=s3` and the `KUNAI_S3_*` and
`AWS_*` variables in `deploy/.env`. Either way, Kubo's datastore is a second
copy of every block.

## Upgrading

The index database carries a schema version. A newer kunai-server upgrades
an older index in place when it starts (back it up first: `backup`). After
upgrading from a milestone 7 build (schema 0), run `resync-kubo` once: it
turns kunai's old recursive Kubo pins into direct pins, so that unpinning a
version also removes its content from IPFS (DECISIONS D59 to D61).

## Operator commands

Run these with `docker compose -f deploy/compose.yaml exec kunai kunai-server <command>`.

| Command | What it does |
| --- | --- |
| `deny <pin or CID> --reason "..."` | Stops serving it, refuses re-publishing, unpins it from Kubo, and purges Cloudflare. Denying a public version CID also denies its text. A block that another pin still uses (the same text, or a copy of the same ciphertext) keeps being served for that pin. Set `KUNAI_DENY_PURGE=1` to delete denied blocks from the store too |
| `allow <pin or CID>` | Undoes a deny. Run `resync-kubo` afterwards to pin it again |
| `denylist` | Lists denied targets and reasons |
| `backup <dir>` | See below |
| `reindex`, `resync-kubo`, `restore-store` | Recovery. See below |

Every option is listed by `kunai-server --help`. Each one also has an
environment variable, and the defaults suit one small box. Limits that
protect the server:

| Variable | Default | What |
| --- | --- | --- |
| `KUNAI_RATE_IP_BURST` / `_PER_MIN` | 30 / 30 | Writes per client address (per /64 for IPv6) |
| `KUNAI_RATE_PIN_BURST` / `_PER_MIN` | 20 / 12 | Writes per pin key |
| `KUNAI_MAX_VERSIONS` | 10000 | Versions per pin |
| `KUNAI_HEADER_TIMEOUT_SECS` | 15 | Time a client has to send request headers |
| `KUNAI_REQUEST_TIMEOUT_SECS` | 60 | Time for a whole request, body included |
| `KUNAI_MAX_CONNECTIONS` | 1024 | Open connections. More are closed on accept |

Content is capped at 1 MiB per version and must be text. That cap is fixed
in `kunai-core`.

## Logs

kunai logs one line per request: the method, the path, the status and the
time taken. A query string shows as `?…`, so share-link keys never reach
the log. The server never receives seeds or pin keys. It sees a link key only
while serving a `?k=` request, and the key is neither logged nor stored.

## Backups

**What must be backed up.** The index database (`/data/kunai.db`) is the only
copy of three things:
- short aliases;
- passkey keychains: losing one means an author cannot restore their key on
  a new device with their passkey;
- the denylist.

Pins and versions in it can be rebuilt from the block store. With local
storage, the block store (`/data/store`) holds the only copy of each block
apart from Kubo's.

**How.** `kunai-server backup <dir>` writes, in order:
- a consistent snapshot of the database (`VACUUM INTO`, safe while the server runs);
- every block the snapshot refers to, each checked against its CID;
- each pin's latest signed IPNS record.

Blocks never change, so running it again into the same directory copies only
new blocks. Back up nightly into a directory, then copy that directory off
the box:

```bash
docker compose -f deploy/compose.yaml exec -T kunai kunai-server backup /data/backup
docker compose -f deploy/compose.yaml cp kunai:/data/backup ./kunai-backup
```

Then copy `./kunai-backup` to other storage (restic, rsync, a bucket). A
backup holds no keys, because the server never has any. Private pins are
ciphertext in it. Public pins are public anyway.

**Restore** onto a fresh box, or after losing the `kunai` volume:

```bash
docker compose -f deploy/compose.yaml stop kunai
docker compose -f deploy/compose.yaml run --rm --no-deps -v "$PWD/kunai-backup:/backup:ro" kunai restore /backup --force
docker compose -f deploy/compose.yaml run --rm --no-deps kunai resync-kubo
docker compose -f deploy/compose.yaml up -d
```

`restore` checks every block against its CID and every IPNS record's
signature before writing it. `--force` is needed when an index database
already exists. `resync-kubo` pins everything in Kubo again and re-publishes
the IPNS records; it skips denied content.

`scripts/m7-compose.sh` runs this whole cycle: back up from the running
stack, delete the data volume, restore, and check that the links still work.

## Recovery without a backup

| Lost | Command | Comes back | Does not come back |
| --- | --- | --- | --- |
| Index database | `reindex` | Pins and versions, from the records in the block store | Aliases, keychains, denylist |
| Block store | `restore-store` | Every block Kubo still holds. It reads only Kubo's local copy and never fetches from the network | Blocks Kubo lost too |
| Kubo datastore | `resync-kubo` | Every block and IPNS record, from the block store | Nothing |

## Upgrading

```bash
git pull
scripts/docker-build.sh
docker compose -f deploy/compose.yaml up -d
```

Back up first. The database schema is created with `IF NOT EXISTS`, and v1
has no migrations.
