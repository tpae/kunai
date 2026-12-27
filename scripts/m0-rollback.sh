#!/usr/bin/env bash
# Milestone 0 (iteration 2): rollback detection with the real binaries.
#  1. The CLI records the head sequence it just published (publish, update),
#     not only the sequences it read. Share links do not touch it.
#  2. After the instance is restored from a backup, a client that saw a
#     newer sequence refuses it, the owner's and one that reads through a
#     share link alike, and --accept-rollback lets it go on, saying which
#     sequence it accepts and which it abandons.
# The whole recovery path: publish v1, back up, publish v2, read it, restore,
# refuse, accept, publish again, verify from the owner's second machine and
# from a stranger's with a share link.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_M0_PORT:-8093}
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT RUST_LOG=warn
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
unset KUNAI_SEED KUNAI_KUBO_API
SERVER=
cleanup() { [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null; rm -rf "$WORK"; }
trap cleanup EXIT
start_server() { $BIN/kunai-server serve & SERVER=$!; for _ in $(seq 50); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && return; sleep 0.2; done; echo "server did not start"; exit 1; }
stop_server() { kill "$SERVER"; wait "$SERVER" 2>/dev/null || true; SERVER=; }
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; exit 1; }
seen() { python3 -c 'import json,os,sys; p=sys.argv[1]; print(json.load(open(p)).get(sys.argv[2], "none") if os.path.exists(p) else "none")' "$KUNAI_CONFIG_DIR/seen.json" "$1"; }
# Somebody else's machine: no seed, a memory of its own.
reader() { KUNAI_CONFIG_DIR=$WORK/reader $BIN/kunai "$@"; }
start_server

# --- 1. Sequences the CLI writes are remembered --------------------------------------------
ADDR=$(echo 'version one' | $BIN/kunai publish -)
PIN=${ADDR##*/p/}
[ "$(seen "$PIN")" = 1 ] && pass "publish records head sequence 1" || fail "after publish seen.json holds $(seen "$PIN"), not 1"
LINK=$($BIN/kunai share "$ADDR" --expires never 2>/dev/null)
[ "$(reader get "$LINK")" = 'version one' ] || fail "the share link does not open"
$BIN/kunai-server backup "$WORK/backup" >/dev/null
echo 'version two' | $BIN/kunai update "$ADDR" - >/dev/null
[ "$(seen "$PIN")" = 2 ] && pass "update records head sequence 2" || fail "after update seen.json holds $(seen "$PIN"), not 2"
OTHER=$(echo 'secret' | $BIN/kunai publish -)
OPIN=${OTHER##*/p/}
L=$($BIN/kunai share "$OTHER" 2>/dev/null)
$BIN/kunai unshare "$OTHER" "$L" >/dev/null
echo 'secret two' | $BIN/kunai update "$OTHER" - >/dev/null
[ "$(seen "$OPIN")" = 2 ] && pass "making and turning off a share link takes no sequence" || fail "after share, unshare and update seen.json holds $(seen "$OPIN"), not 2"
[ "$($BIN/kunai get "$ADDR")" = 'version two' ] && [ "$(reader get "$LINK")" = 'version two' ] && pass "the owner and the holder of a link read version 2" || fail "get v2"

# --- 2. The instance is restored from the backup taken at version 1 --------------------------
# --keep-grants, so that the reader's link is still there to look through, and
# --exact, as when the store went with the index: by default a restore takes
# the newer versions the store still has, and there is no rollback to refuse.
stop_server
$BIN/kunai-server restore "$WORK/backup" --force --keep-grants --exact >/dev/null
start_server
refuses() { # who, command...: must fail, name the rollback and the way on
  local who=$1 out; shift
  if out=$("$@" 2>&1); then fail "$who: accepted a rolled-back head"; fi
  echo "$out" | grep -q 'rollback' && echo "$out" | grep -q -- '--accept-rollback' && pass "$who refuses the rolled-back head and names --accept-rollback" || fail "$who: $out"
}
for cmd in get history verify; do
  refuses "$cmd" $BIN/kunai $cmd "$ADDR"
  refuses "$cmd through a share link" reader $cmd "$LINK"
done
if OUT=$(echo 'version three' | $BIN/kunai update "$ADDR" - 2>&1); then fail "update published over a rolled-back head"; fi
echo "$OUT" | grep -q rollback && pass "update refuses to publish on a rolled-back head" || fail "update: $OUT"
if OUT=$($BIN/kunai share "$ADDR" 2>&1); then fail "share made a link to a rolled-back head"; fi
echo "$OUT" | grep -q rollback && pass "share refuses a rolled-back head" || fail "share: $OUT"
[ "$(seen "$PIN")" = 2 ] && pass "a refusal never lowers the remembered sequence" || fail "seen changed on refusal"

# --- 3. Accepting the rollback ---------------------------------------------------------------
OUT=$($BIN/kunai get --accept-rollback "$ADDR" 2>"$WORK/err")
ERR=$(cat "$WORK/err")
[ "$OUT" = 'version one' ] && pass "get --accept-rollback reads the restored state" || fail "accepted get printed: $OUT"
echo "$ERR" | grep -q 'sequence 1' && echo "$ERR" | grep -q 'sequence 2' && echo "$ERR" | grep -qi 'lost on this instance' \
  && pass "the acceptance names the accepted and abandoned sequences and says later versions are lost: $(echo "$ERR" | head -c 200)" || fail "acceptance message: $ERR"
[ "$(seen "$PIN")" = 1 ] && pass "accepting resets the remembered sequence for that pin" || fail "seen after accept: $(seen "$PIN")"
[ "$(seen "$OPIN")" = 2 ] && pass "other pins keep their remembered sequence" || fail "other pin changed"
echo 'version two again' | $BIN/kunai update "$ADDR" - >/dev/null && pass "publishing again after accepting" || fail "update after accept"
[ "$(seen "$PIN")" = 2 ] && pass "the new publish is recorded" || fail "seen after republish: $(seen "$PIN")"
# The other flags exist and accept silently when nothing was rolled back.
for cmd in history verify diff; do $BIN/kunai $cmd --accept-rollback "$ADDR" >/dev/null 2>"$WORK/err" || fail "$cmd --accept-rollback: $(cat "$WORK/err")"; [ ! -s "$WORK/err" ] || fail "$cmd --accept-rollback said: $(cat "$WORK/err")"; done
echo 'version three' | $BIN/kunai update --accept-rollback "$ADDR" - >/dev/null && pass "history, verify, diff and update take --accept-rollback" || fail "update --accept-rollback"

# --- 4. Clean clients verify the pin -----------------------------------------------------------
clean() { # who, address: a machine that remembers nothing
  local v; v=$($BIN/kunai verify "$2")
  echo "$v" | grep -q 'v3 of 3' && pass "$1 verifies the pin: version 3 of 3" || fail "$1: verify: $v"
  [ "$($BIN/kunai get "$2")" = 'version three' ] && pass "$1 reads the republished version" || fail "$1: get"
}
mkdir "$WORK/cli2" && cp "$WORK/cli/seed" "$WORK/cli2/seed"
KUNAI_CONFIG_DIR=$WORK/cli2 clean "the owner's second machine" "$ADDR"
KUNAI_CONFIG_DIR=$WORK/cli3 clean "a clean machine with a share link" "$LINK"
[ ! -e "$WORK/cli3/seed" ] && [ ! -e "$WORK/reader/seed" ] || fail "reading a link made a key file"
echo "milestone 0 rollback recovery: all checks passed"
