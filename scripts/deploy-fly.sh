#!/usr/bin/env bash
# Puts the code that is checked out on kunai.io (docs/operations/fly.md) and waits until it
# works: from outside, and by the server's own canary. CI runs it for each merge into main.
#   scripts/deploy-fly.sh
# Needs flyctl, signed in or with FLY_API_TOKEN.
set -euo pipefail
cd "$(dirname "$0")/.."
APP=kunai-io
URL=https://kunai.io

if [ -n "${CI:-}" ] && [ -z "${FLY_API_TOKEN:-}" ]; then
  echo "no FLY_API_TOKEN among the repository's secrets: docs/operations/fly.md, step 9" >&2
  exit 1
fi
flyctl config validate --strict --config deploy/fly/fly.toml
flyctl deploy . --config deploy/fly/fly.toml --ha=false --remote-only

echo "waiting for $URL"
up=
for _ in $(seq 40); do
  if curl -fsS -m 5 "$URL/healthz" 2> /dev/null | grep -q '"up":true'; then up=1; break; fi
  sleep 3
done
[ -n "$up" ] || { echo "FAIL $URL does not answer. To go back: docs/operations/fly.md, step 9" >&2; exit 1; }

# The canary of a server that has just started publishes, reads and unpins within a minute.
# A deploy token may not be allowed to ask for it: then this says so and does not fail.
detail=
for _ in $(seq 20); do
  detail=$(flyctl ssh console -a "$APP" --container kubo -C "wget -qO- http://127.0.0.1:8090/healthz" 2> /dev/null || true)
  if grep -q '"canary":{"at":[1-9][0-9]*,"failed":null,"ok":true' <<< "$detail"; then
    echo "ok   $URL runs $(git rev-parse --short HEAD), and its canary works"
    exit 0
  fi
  [ -n "$detail" ] || break
  sleep 5
done
if [ -z "$detail" ]; then
  echo "note $URL runs $(git rev-parse --short HEAD) and answers. Its canary could not be asked"
  exit 0
fi
echo "FAIL $URL answers, but its canary did not pass: $detail" >&2
exit 1
