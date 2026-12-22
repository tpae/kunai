#!/usr/bin/env bash
# The real server next to a real Kubo container that is stopped, paused and
# started again: every write answers quickly all the same, and Kubo has
# exactly the right pins once it is back. Its own container and ports.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_AWAY_PORT:-8094}
export KUNAI_KUBO_CONTAINER=kunai-kubo-away KUNAI_KUBO_RPC_PORT=5019 KUNAI_KUBO_GW_PORT=8019
RPC=http://127.0.0.1:5019/api/v0
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT RUST_LOG=error
export KUNAI_KUBO_API=http://127.0.0.1:5019 KUNAI_KUBO_OFFLINE=true KUNAI_KUBO_GC_MIN_GAP_SECS=0
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
SERVER=
cleanup() { [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null; scripts/kubo-offline.sh stop; rm -rf "$WORK"; }
trap cleanup EXIT
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; curl -s "$KUNAI_INSTANCE/healthz" || true; exit 1; }
scripts/kubo-offline.sh start
$BIN/kunai-server serve & SERVER=$!
for _ in $(seq 50); do curl -s "$KUNAI_INSTANCE/healthz" >/dev/null && break; sleep 0.2; done

health() { curl -s "$KUNAI_INSTANCE/healthz"; }
field() { sed -n "s/.*\"$1\":\([0-9a-z]*\).*/\1/p"; }
content() { sed -n 's/.*"content": "\([^"]*\)".*/\1/p'; }
pin() { sed -n 's/.*"pin": "\([^"]*\)".*/\1/p' | head -1; }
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
    if health | grep -q '"depth":0' && health | grep -q '"oldest_removal_secs":null'; then
      pass "Kubo caught up $(( ($(date +%s%N) - t0) / 1000000 )) ms after it was back"; return
    fi
    sleep 0.1
  done
  fail "Kubo did not catch up"
}

for how in stop pause; do
  echo "one $how" > "$WORK/a"; echo "two $how" > "$WORK/b"; echo "three $how" > "$WORK/c"; echo "four $how" > "$WORK/d"
  A=$($BIN/kunai --json publish --public "$WORK/a"); PA=$(echo "$A" | pin); CA=$(echo "$A" | content)
  B=$($BIN/kunai --json publish --public "$WORK/b"); PB=$(echo "$B" | pin); CB=$(echo "$B" | content)
  R=$($BIN/kunai publish "$WORK/a")
  caught_up >/dev/null
  pinned "$CA" && pinned "$CB" || fail "not pinned before the $how"

  TOOK=
  docker "$how" "$KUNAI_KUBO_CONTAINER" >/dev/null
  quick publish $BIN/kunai --json publish --public "$WORK/c"; CC=$(content < "$WORK/out")
  quick update $BIN/kunai --json update "$KUNAI_INSTANCE/p/$PA" "$WORK/d"; CD=$(content < "$WORK/out")
  quick revoke $BIN/kunai revoke "$R"
  quick unpin $BIN/kunai unpin "$KUNAI_INSTANCE/p/$PA" --version 1
  quick deny $BIN/kunai-server deny "$PB" --reason test
  pass "docker $how: every write succeeded:${TOOK%,}"
  [ "$(curl -s "$KUNAI_INSTANCE/p/$PA")" = "four $how" ] && [ "$(curl -s -o /dev/null -w '%{http_code}' "$KUNAI_INSTANCE/p/$PB")" = 451 ] \
    && [ "$(curl -s -o /dev/null -w '%{http_code}' "$KUNAI_INSTANCE/p/$PA/v/1/raw")" = 410 ] || fail "what is served"
  pass "removed and denied content is not served"
  sleep 2
  H=$(health); D=$(echo "$H" | field depth); O=$(echo "$H" | field oldest_secs)
  [ "$D" -ge 5 ] && [ "$O" -ge 1 ] && pass "/healthz: $D operations queued, the oldest for $O s" || fail "healthz"
  if [ "$how" = stop ]; then docker start "$KUNAI_KUBO_CONTAINER" >/dev/null; else docker unpause "$KUNAI_KUBO_CONTAINER" >/dev/null; fi
  caught_up
  pinned "$CC" && pinned "$CD" || fail "new content is not pinned"
  has "$CA" && fail "the unpinned version is still in Kubo"
  has "$CB" && fail "the denied content is still in Kubo"
  pass "what was published is pinned; what was unpinned and denied is gone from Kubo"
done
echo "kubo away: all checks passed"
