#!/usr/bin/env bash
# Milestone 0 (iteration 2): rollback detection with the real binaries.
#  1. The CLI records the head sequence it just published (publish, update,
#     revoke), not only the sequences it read.
#  2. After the instance is restored from a backup, a client that saw a
#     newer sequence refuses it, and --accept-rollback lets it go on, saying
#     which sequence it accepts and which it abandons.
# The whole recovery path: publish v1, back up, publish v2, read it, restore,
# refuse, accept, publish again, verify from a second clean client.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_M0_PORT:-8093}
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT RUST_LOG=warn
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
SERVER=
cleanup() { [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null; rm -rf "$WORK"; }
trap cleanup EXIT
start_server() { $BIN/kunai-server serve & SERVER=$!; for _ in $(seq 50); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && return; sleep 0.2; done; echo "server did not start"; exit 1; }
stop_server() { kill "$SERVER"; wait "$SERVER" 2>/dev/null || true; SERVER=; }
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; exit 1; }
seen() { python3 -c 'import json,os,sys; p=sys.argv[1]; print(json.load(open(p)).get(sys.argv[2], "none") if os.path.exists(p) else "none")' "$KUNAI_CONFIG_DIR/seen.json" "$1"; }
start_server

# --- 1. Sequences the CLI writes are remembered --------------------------------------------
LINK=$(echo 'version one' | $BIN/kunai publish --public -)
PIN=${LINK##*/p/}
[ "$(seen "$PIN")" = 1 ] && pass "publish records head sequence 1" || fail "after publish seen.json holds $(seen "$PIN"), not 1"
$BIN/kunai-server backup "$WORK/backup" >/dev/null
echo 'version two' | $BIN/kunai update "$LINK" - >/dev/null
[ "$(seen "$PIN")" = 2 ] && pass "update records head sequence 2" || fail "after update seen.json holds $(seen "$PIN"), not 2"
PRIV=$(echo 'secret' | $BIN/kunai publish -)
PPIN=$(echo "${PRIV##*/p/}" | cut -d'?' -f1)
$BIN/kunai revoke "$PRIV" >/dev/null 2>&1
[ "$(seen "$PPIN")" = 2 ] && pass "revoke records head sequence 2" || fail "after revoke seen.json holds $(seen "$PPIN"), not 2"
[ "$($BIN/kunai get "$LINK")" = 'version two' ] && pass "read version 2" || fail "get v2"

# --- 2. The instance is restored from the backup taken at version 1 --------------------------
stop_server
$BIN/kunai-server restore "$WORK/backup" --force >/dev/null
start_server
for cmd in get history verify; do
  if OUT=$($BIN/kunai $cmd "$LINK" 2>&1); then fail "$cmd accepted a rolled-back head"; fi
  echo "$OUT" | grep -q 'rollback' && echo "$OUT" | grep -q -- '--accept-rollback' && pass "$cmd refuses the rolled-back head and names --accept-rollback" || fail "$cmd: $OUT"
done
if OUT=$(echo 'version three' | $BIN/kunai update "$LINK" - 2>&1); then fail "update published over a rolled-back head"; fi
echo "$OUT" | grep -q rollback && pass "update refuses to publish on a rolled-back head" || fail "update: $OUT"
[ "$(seen "$PIN")" = 2 ] && pass "a refusal never lowers the remembered sequence" || fail "seen changed on refusal"

# --- 3. Accepting the rollback ---------------------------------------------------------------
OUT=$($BIN/kunai get --accept-rollback "$LINK" 2>"$WORK/err")
ERR=$(cat "$WORK/err")
[ "$OUT" = 'version one' ] && pass "get --accept-rollback reads the restored state" || fail "accepted get printed: $OUT"
echo "$ERR" | grep -q 'sequence 1' && echo "$ERR" | grep -q 'sequence 2' && echo "$ERR" | grep -qi 'lost on this instance' \
  && pass "the acceptance names the accepted and abandoned sequences and says later versions are lost: $(echo "$ERR" | head -c 200)" || fail "acceptance message: $ERR"
[ "$(seen "$PIN")" = 1 ] && pass "accepting resets the remembered sequence for that pin" || fail "seen after accept: $(seen "$PIN")"
[ "$(seen "$PPIN")" = 2 ] && pass "other pins keep their remembered sequence" || fail "other pin changed"
echo 'version two again' | $BIN/kunai update "$LINK" - >/dev/null && pass "publishing again after accepting" || fail "update after accept"
[ "$(seen "$PIN")" = 2 ] && pass "the new publish is recorded" || fail "seen after republish: $(seen "$PIN")"
# The other flags exist and accept silently only when nothing was rolled back.
for cmd in history verify; do $BIN/kunai $cmd --accept-rollback "$LINK" >/dev/null 2>&1 || fail "$cmd --accept-rollback"; done
if OUT=$($BIN/kunai revoke --accept-rollback "$LINK" 2>&1); then fail "revoke of a public pin"; fi
echo "$OUT" | grep -qi 'private' && pass "revoke takes --accept-rollback" || fail "revoke flag: $OUT"

# --- 4. A second, clean client verifies the pin ----------------------------------------------
export KUNAI_CONFIG_DIR=$WORK/cli2
V=$($BIN/kunai verify "$LINK")
echo "$V" | grep -q 'v2 of 2' && pass "a clean client verifies the pin: version 2 of 2" || fail "clean verify: $V"
[ "$($BIN/kunai get "$LINK")" = 'version two again' ] && pass "a clean client reads the republished version" || fail "clean get"
echo "milestone 0 rollback recovery: all checks passed"
