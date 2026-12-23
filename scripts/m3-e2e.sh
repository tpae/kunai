#!/usr/bin/env bash
# Milestone 3, with the real binaries: kunai-server next to offline Kubo in
# Docker, and the kunai CLI used the way an agent would use it. Also
# exercises the recovery commands: losing Kubo's datastore and losing the
# block store.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_E2E_PORT:-8090}
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT
export KUNAI_KUBO_API=http://127.0.0.1:5001 KUNAI_KUBO_OFFLINE=true RUST_LOG=warn
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
scripts/kubo-offline.sh start
SERVER=
cleanup() { [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null; scripts/kubo-offline.sh stop; rm -rf "$WORK"; }
trap cleanup EXIT
start_server() { $BIN/kunai-server serve & SERVER=$!; for _ in $(seq 50); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && return; sleep 0.2; done; echo "server did not start"; exit 1; }
start_server
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; exit 1; }
kubo_done() { for _ in $(seq 300); do curl -s "$KUNAI_INSTANCE/healthz" | grep -q '"depth":0' && return; sleep 0.2; done; echo "FAIL Kubo's queue did not empty"; exit 1; }

# Publish a private pin from stdin, read it with one curl and with the CLI.
LINK=$(printf '# Agent context\n\nUse the staging database.\n' | $BIN/kunai publish -)
[[ "$LINK" == *"?k="* ]] && pass "private by default: $LINK" || fail "no key in link"
[ "$(curl -s "$LINK")" = "$(printf '# Agent context\n\nUse the staging database.\n')" ] && pass "curl with ?k= returns the exact bytes" || fail curl
PLAIN=${LINK%%\?*}
[ "$(curl -s -o /dev/null -w '%{http_code}' "$PLAIN")" = 403 ] && pass "without the key: 403" || fail "no-key status"
curl -sD - -o /dev/null "$LINK" | grep -qi '^cache-control: no-store' && pass "keyed response is no-store" || fail "cache"
$BIN/kunai get "$LINK" | grep -q staging && pass "kunai get verifies and decrypts locally" || fail get

# Public pin, new version, history, permanent link, JSON output.
J=$(echo 'v1' | $BIN/kunai --json publish --public --title Notes -)
PUB=$(echo "$J" | sed -n 's/.*"latest": "\(.*\)".*/\1/p')
V1=$(echo "$J" | sed -n 's/.*"permanent": "\(.*\)".*/\1/p')
echo 'v2' | $BIN/kunai update "$PUB" - >/dev/null
[ "$(curl -s "$PUB")" = v2 ] && pass "latest link follows the new version" || fail latest
[ "$(curl -s "$V1")" = v1 ] && pass "permanent link stays on version 1" || fail permanent
curl -sD - -o /dev/null "$PUB" | grep -qi '^kunai-number: 2; latest' && pass "provenance headers" || fail headers
[ "$($BIN/kunai history "$PUB" | wc -l)" -eq 2 ] && pass "history: 2 versions" || fail history
kubo_done
$BIN/kunai verify "$PUB" --gateway http://127.0.0.1:8088 | grep -q 'v2 of 2' && pass "verified through Kubo's gateway, no kunai server" || fail gateway

# Revoke.
NEW=$($BIN/kunai revoke "$LINK" 2>/dev/null)
[ "$(curl -s -o /dev/null -w '%{http_code}' "$LINK")" = 403 ] && pass "old share link fails after revoke" || fail revoke-old
curl -s "$NEW" | grep -q staging && pass "new share link works" || fail revoke-new

# Recovery 1: Kubo loses its datastore.
kubo_done
scripts/kubo-offline.sh start >/dev/null
$BIN/kunai verify "$PUB" --gateway http://127.0.0.1:8088 >/dev/null 2>&1 && fail "fresh Kubo should be empty"
$BIN/kunai-server resync-kubo >/dev/null
$BIN/kunai verify "$PUB" --gateway http://127.0.0.1:8088 >/dev/null && pass "resync-kubo restores blocks and IPNS in a fresh Kubo" || fail resync

# Recovery 2: the block store is lost; Kubo still has every block.
kill $SERVER; wait $SERVER 2>/dev/null || true
rm -rf "$KUNAI_DATA/store"
$BIN/kunai-server restore-store >/dev/null
start_server
[ "$(curl -s "$V1")" = v1 ] && pass "restore-store rebuilds the block store from Kubo" || fail restore

# Recovery 3: the index database is lost; the block store has everything.
kill $SERVER; wait $SERVER 2>/dev/null || true
rm -f "$KUNAI_DATA"/kunai.db*
$BIN/kunai-server reindex >/dev/null
start_server
[ "$(curl -s "$PUB")" = v2 ] && curl -s "$NEW" | grep -q staging && pass "reindex rebuilds the index from the block store" || fail reindex

# Unpin.
$BIN/kunai unpin "$PUB" >/dev/null 2>&1
[ "$(curl -s -o /dev/null -w '%{http_code}' "$PUB")" = 410 ] && pass "unpin removes the pin" || fail unpin
echo "milestone 3 end to end: all checks passed"
