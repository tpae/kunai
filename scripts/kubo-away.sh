#!/usr/bin/env bash
# The real server next to a real Kubo container that is stopped, paused and
# started again: every write answers quickly all the same, and Kubo has
# exactly the right pins once it is back. What is served meanwhile is checked
# through share links. Its own container and ports.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_AWAY_PORT:-8094}
OPERATOR=127.0.0.1:$((PORT + 100))
export KUNAI_KUBO_CONTAINER=kunai-kubo-away KUNAI_KUBO_RPC_PORT=5019 KUNAI_KUBO_GW_PORT=8019
RPC=http://127.0.0.1:5019/api/v0
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_OPERATOR_BIND=$OPERATOR KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT RUST_LOG=error
export KUNAI_KUBO_API=http://127.0.0.1:5019 KUNAI_KUBO_OFFLINE=true
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
unset KUNAI_SEED
SERVER=
cleanup() { [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null; scripts/kubo-offline.sh stop; rm -rf "$WORK"; }
trap cleanup EXIT
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; curl -s "http://$OPERATOR/healthz" || true; exit 1; }
scripts/kubo-offline.sh start
$BIN/kunai-server serve & SERVER=$!
for _ in $(seq 50); do curl -s "$KUNAI_INSTANCE/healthz" >/dev/null && break; sleep 0.2; done

health() { curl -s "http://$OPERATOR/healthz" | grep -o '"kubo_queue":{[^}]*}'; }
field() { sed -n "s/.*\"$1\":\([0-9a-z]*\).*/\1/p"; }
content() { sed -n 's/.*"content": "\([^"]*\)".*/\1/p'; }
version() { sed -n 's/.*"version": "\([^"]*\)".*/\1/p'; }
pin() { sed -n 's/.*"pin": "\([^"]*\)".*/\1/p' | head -1; }
link() { sed -n 's/.*"link": "\([^"]*\)".*/\1/p'; }
code() { curl -s -o /dev/null -w '%{http_code}' "$1"; }
pinned() { curl -s -m 20 -X POST "$RPC/pin/ls?type=direct&arg=$1" | grep -q '"Keys"'; }
has() { curl -s -m 20 -X POST "$RPC/block/stat?offline=true&arg=$1" | grep -q '"Size"'; }
quick() { # what, command...: fails if it takes over 3 s (a debug build)
  local what=$1 t0 t1; shift; t0=$(date +%s%N)
  "$@" >"$WORK/out" 2>"$WORK/err" || { cat "$WORK/err"; fail "$what"; }
  t1=$(( ($(date +%s%N) - t0) / 1000000 ))
  [ "$t1" -lt 3000 ] || fail "$what took $t1 ms"
  TOOK="$TOOK $what $t1 ms,"
}
caught_up() {
  local t0; t0=$(date +%s%N)
  for _ in $(seq 600); do
    if health | grep -q '"depth":0'; then
      pass "Kubo caught up $(( ($(date +%s%N) - t0) / 1000000 )) ms after it was back"; return
    fi
    sleep 0.1
  done
  fail "Kubo did not catch up"
}

for how in stop pause; do
  echo "one $how" > "$WORK/a"; echo "two $how" > "$WORK/b"; echo "three $how" > "$WORK/c"; echo "four $how" > "$WORK/d"
  A=$($BIN/kunai --json publish --share never "$WORK/a" 2>/dev/null); PA=$(echo "$A" | pin); CA=$(echo "$A" | content); VA=$(echo "$A" | version); LA=$(echo "$A" | link)
  B=$($BIN/kunai --json publish --share never "$WORK/b" 2>/dev/null); PB=$(echo "$B" | pin); CB=$(echo "$B" | content); VB=$(echo "$B" | version); LB=$(echo "$B" | link)
  R=$($BIN/kunai share "$PA" 2>/dev/null)
  [ "$(curl -s "$LA")" = "one $how" ] && [ "$(curl -s "$LB")" = "two $how" ] && [ "$(code "$R")" = 200 ] || fail "the links before the $how"
  caught_up >/dev/null
  pinned "$VA" && pinned "$VB" || fail "not pinned before the $how"

  TOOK=
  docker "$how" "$KUNAI_KUBO_CONTAINER" >/dev/null
  quick publish $BIN/kunai --json publish "$WORK/c"; VC=$(version < "$WORK/out")
  quick update $BIN/kunai --json update "$KUNAI_INSTANCE/p/$PA" "$WORK/d"; VD=$(version < "$WORK/out")
  quick share $BIN/kunai share "$PA"; LN=$(cat "$WORK/out")
  quick unshare $BIN/kunai unshare "$PA" "$R"
  quick unpin $BIN/kunai unpin "$KUNAI_INSTANCE/p/$PA" --version 1
  quick deny $BIN/kunai-server deny "$PB" --reason test
  pass "docker $how: every write succeeded:${TOOK%,}"
  [ "$(curl -s "$LA")" = "four $how" ] && [ "$(curl -s "$LN")" = "four $how" ] && [ "$($BIN/kunai get "$PA")" = "four $how" ] || fail "the new version is not served"
  [ "$(code "$LA/v/1/raw")" = 404 ] && [ "$(code "$KUNAI_INSTANCE/ipfs/$CA")" = 404 ] || fail "the removed version: $(code "$LA/v/1/raw") $(code "$KUNAI_INSTANCE/ipfs/$CA")"
  [ "$(code "$LB")" = 410 ] && [ "$(code "$KUNAI_INSTANCE/ipfs/$CB")" = 451 ] || fail "the denied pin: $(code "$LB") $(code "$KUNAI_INSTANCE/ipfs/$CB")"
  [ "$(code "$R")" = 404 ] || fail "the link that was turned off"
  pass "new content and links are served; removed and denied content and the link turned off are not"
  sleep 2
  H=$(health); D=$(echo "$H" | field depth); O=$(echo "$H" | field oldest_secs)
  [ "$D" -ge 5 ] && [ "$O" -ge 1 ] && pass "/healthz: $D operations queued, the oldest for $O s" || fail "healthz"
  if [ "$how" = stop ]; then docker start "$KUNAI_KUBO_CONTAINER" >/dev/null; else docker unpause "$KUNAI_KUBO_CONTAINER" >/dev/null; fi
  caught_up
  pinned "$VC" && pinned "$VD" || fail "the new records are not pinned"
  has "$VB" && fail "the denied pin's record is still in Kubo"
  for c in "$CA" "$CB"; do has "$c" && fail "content is in Kubo"; done
  pass "the records of what was published are pinned; the denied pin's are gone; no content was ever there"
done
echo "kubo away: all checks passed"
