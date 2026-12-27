#!/usr/bin/env bash
# Official pins end to end: publish the guides to a running instance with
# scripts/official-pins.sh, restart it with the file, and look at the result
# in a browser. Usage: scripts/official-test.sh
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
W=$(mktemp -d)
PORT=${KUNAI_BROWSER_PORT:-8091}
export KUNAI_DATA=$W/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://localhost:$PORT KUNAI_CONTACT_EMAIL=reports@example.test RUST_LOG=warn
export KUNAI_CLI=$PWD/target/debug/kunai KUNAI_SERVER_BIN=$PWD/target/debug/kunai-server KUNAI_CONFIG_DIR=$W/operator NODE_PATH=${NODE_PATH:-$(npm root -g)}
SERVER=
stop() { if [ -n "$SERVER" ]; then kill "$SERVER" 2>/dev/null; wait "$SERVER" 2>/dev/null || true; fi; SERVER=; }
trap 'stop; rm -rf "$W"' EXIT
start() {
  target/debug/kunai-server serve & SERVER=$!
  for _ in $(seq 50); do curl -sf "http://127.0.0.1:$PORT/healthz" >/dev/null && return; sleep 0.2; done
  echo "the server did not start" >&2; exit 1
}
start
scripts/official-pins.sh "$W/official.toml"
# A pin of the operator's own, added by hand, survives the next run; a guide
# whose text changed gets a new version, the others none.
NEWS=$(echo '# News' | "$KUNAI_CLI" --instance "$KUNAI_PUBLIC_URL" --json publish --share never --title news.md -)
of() { printf '%s' "$NEWS" | sed -n "s/.*\"$1\": *\"\([^\"]*\)\".*/\1/p"; }
printf '[[pin]]\nname = "news.md"\npin = "%s"\nlink = "%s"\n' "$(of pin)" "$(of link)" >> "$W/official.toml"
cp "$W/official.toml" "$W/first.toml"
KUNAI_CONTACT_EMAIL=new@example.test scripts/official-pins.sh "$W/official.toml" 2> "$W/again"
cat "$W/again" >&2
[ "$(grep -c unchanged "$W/again")" = 2 ] && grep -q 'about.md: new version' "$W/again"
[ "$(grep -E '^(pin|link)' "$W/first.toml" | sort)" = "$(grep -E '^(pin|link)' "$W/official.toml" | sort)" ]
stop
export KUNAI_OFFICIAL=$W/official.toml
start
node tests/browser/official.mjs "$KUNAI_PUBLIC_URL" "$W/official.toml"
