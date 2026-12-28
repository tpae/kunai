#!/usr/bin/env bash
# Does a timestamp complete in the real world? Bitcoin takes hours, so this has
# two steps, to be run a day apart:
#
#   scripts/real-timestamp.sh begin  <new directory> [<instance>]
#   scripts/real-timestamp.sh finish <the same directory>
#
# begin publishes a throwaway pin with a key of its own, stamps it with the real
# calendars and writes down what to check. Without an instance it runs one of its
# own, which keeps its data in the directory. finish completes the proof, checks
# it with `kunai proof` against two sources of block headers, and then checks the
# same file with the official OpenTimestamps client, from PyPI.
#
#   scripts/real-timestamp.sh official <file>     that last check alone, of <file> and <file>.ots
#
# The directory holds the pin's key: it opens this one pin and nothing else, but
# do not publish it. It can be moved to another machine between the two steps.
# finish ends with 3 while the proof is not there yet: run it again later.
# Needs Rust, curl and Python 3; sends one hash to the calendars that
# KUNAI_CALENDARS names (the four public ones when it is not set).
set -euo pipefail
cd "$(dirname "$0")/.."
STEP=${1:-}; DIR=${2:-}
usage() { sed -n '2,/^set/p' "$0" | sed '$d;s/^# \{0,1\}//' >&2; exit 2; }
[ -n "$STEP" ] && [ -n "$DIR" ] || usage
fail() { echo "FAIL $*" >&2; exit 1; }
pass() { echo "ok   $*"; }
field() { python3 -I -c 'import json,sys
v = json.load(open(sys.argv[1]))
for k in sys.argv[2].split("."): v = (v or {}).get(k)
print("" if v is None else " ".join(map(str, v)) if isinstance(v, list) else v)' "$1" "$2"; }

# The official client asks a Bitcoin node of one's own. Without one it says which
# block has to have which merkle root, and that is looked up at two sources.
official() {
  local file=$1 venv said height root src hash got
  venv=$(mktemp -d); trap 'rm -rf "$venv"' RETURN
  if ! { python3 -m venv "$venv" && "$venv/bin/pip" install -q --disable-pip-version-check opentimestamps-client==0.8.0; } > "$venv/log" 2>&1; then
    tail -n 3 "$venv/log"; echo "NOT CHECKED with the official client: it could not be installed"; return 0
  fi
  said=$("$venv/bin/ots" --no-cache --no-bitcoin verify -f "$file" "$file.ots" 2>&1) || true
  echo "$said" | sed 's/^/     ots: /'
  grep -q 'To verify manually' <<< "$said" || fail "the official client finds no Bitcoin block in the proof"
  while read -r height root; do
    for src in https://blockstream.info/api https://mempool.space/api; do
      hash=$(curl -sSf -m 20 "$src/block-height/$height")
      got=$(curl -sSf -m 20 "$src/block/$hash" | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["merkle_root"])')
      [ "$got" = "$root" ] || fail "$src: block $height has the merkle root $got, and the proof leads to $root"
      pass "block $height has the merkle root that the official client works out, says $src"
    done
  done < <(sed -nE 's/.*Bitcoin block ([0-9]+) has merkleroot ([0-9a-f]{64}).*/\1 \2/p' <<< "$said" | sort -u)
}
if [ "$STEP" = official ]; then official "$DIR"; exit; fi

cargo build --quiet -p kunai-server -p kunai-cli
BIN=${CARGO_TARGET_DIR:-$PWD/target}/debug
unset KUNAI_SEED KUNAI_LINK KUNAI_AGENT KUNAI_KUBO_API KUNAI_BITCOIN_SOURCES KUNAI_BITCOIN_NODE
umask 077
SERVER=
trap '[ -z "$SERVER" ] || { kill "$SERVER"; wait "$SERVER"; } 2>/dev/null || true' EXIT
own_instance() {
  local port=${KUNAI_INSTANCE##*:}
  KUNAI_CALENDARS=off KUNAI_DATA=$DIR/data KUNAI_BIND=127.0.0.1:$port KUNAI_OPERATOR_BIND=127.0.0.1:$((port + 1)) \
    KUNAI_PUBLIC_URL=$KUNAI_INSTANCE RUST_LOG=warn "$BIN/kunai-server" serve >> "$DIR/server.log" 2>&1 &
  SERVER=$!
  for _ in $(seq 100); do curl -sf --noproxy '*' "$KUNAI_INSTANCE/healthz" > /dev/null && return; sleep 0.1; done
  fail "the instance did not start: $DIR/server.log"
}

case $STEP in
begin)
  [ ! -e "$DIR" ] || fail "$DIR exists"
  mkdir -p "$DIR"; DIR=$(cd "$DIR" && pwd)
  export KUNAI_CONFIG_DIR=$DIR/key KUNAI_INSTANCE=${3:-http://127.0.0.1:${KUNAI_TIMESTAMP_PORT:-8480}}
  echo "$KUNAI_INSTANCE" > "$DIR/instance"
  if [ -z "${3:-}" ]; then touch "$DIR/own"; own_instance; fi
  date -u +%s > "$DIR/begun"
  echo "A throwaway text, to see a timestamp complete. Begun $(date -u +%FT%TZ)." > "$DIR/text"
  "$BIN/kunai" --json publish --title 'a timestamp, tried' "$DIR/text" > "$DIR/published.json"
  PIN=$(field "$DIR/published.json" pin) VERSION=$(field "$DIR/published.json" version)
  "$BIN/kunai" --json stamp "$PIN" > "$DIR/stamped.json"
  [ "$(field "$DIR/stamped.json" version)" = "$VERSION" ] || fail "another version was stamped"
  # What is stamped is the version's record: its bytes, and the hash in its CID.
  curl -sSf "$KUNAI_INSTANCE/ipfs/$VERSION?format=raw" -o "$DIR/version"
  cp "$(field "$DIR/stamped.json" file)" "$DIR/version.ots.begun"
  cat > "$DIR/CHECK" <<TXT
Begun         $(date -u -d "@$(cat "$DIR/begun")" +%FT%TZ 2>/dev/null || date -u +%FT%TZ)
Instance      $KUNAI_INSTANCE$([ ! -e "$DIR/own" ] || echo " (its data is in this directory)")
Pin           $PIN
Version       $VERSION
SHA-256 of the version's record, which is what the calendars were asked about
under another value: $(python3 -I -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$DIR/version")
Calendars     $(field "$DIR/stamped.json" calendars)
State         $(field "$DIR/stamped.json" state)

After some hours, at best a day:

  scripts/real-timestamp.sh finish $DIR

It has to say that the proof is complete, name one Bitcoin block mined after
the time above, and that two sources and the official client agree on it.
TXT
  cat "$DIR/CHECK"
  ;;
finish)
  DIR=$(cd "$DIR" && pwd)
  export KUNAI_CONFIG_DIR=$DIR/key KUNAI_INSTANCE; KUNAI_INSTANCE=$(cat "$DIR/instance")
  [ ! -e "$DIR/own" ] || own_instance
  PIN=$(field "$DIR/published.json" pin) VERSION=$(field "$DIR/published.json" version)
  "$BIN/kunai" --json stamp "$PIN" --upgrade > "$DIR/upgraded.json"
  if [ "$(field "$DIR/upgraded.json" state)" != complete ]; then
    echo "not complete yet, begun $((($(date -u +%s) - $(cat "$DIR/begun")) / 3600)) hours ago: run this again later"; exit 3
  fi
  pass "the calendars completed the proof"
  "$BIN/kunai" --json proof "$PIN" > "$DIR/proof.json"
  [ "$(field "$DIR/proof.json" state)" = complete ] && [ "$(field "$DIR/proof.json" version)" = "$VERSION" ] || fail "kunai proof: $(cat "$DIR/proof.json")"
  [ "$(field "$DIR/proof.json" sources | wc -w)" -ge 2 ] || fail "the header is not from two sources: $(cat "$DIR/proof.json")"
  pass "kunai proof: block $(field "$DIR/proof.json" block), by $(field "$DIR/proof.json" sources); existed by $(field "$DIR/proof.json" existed_by)"
  # A block's time may be up to two hours off.
  [ "$(field "$DIR/proof.json" time)" -ge $(($(cat "$DIR/begun") - 7200)) ] || fail "the block is older than the version"
  pass "the block was mined after this began"
  cp "$(field "$DIR/upgraded.json" file)" "$DIR/version.ots"
  cmp -s "$DIR/version.ots" "$DIR/version.ots.begun" && fail "the proof did not change, and says that it is complete"
  official "$DIR/version"
  echo; echo "Keep $DIR/version and $DIR/version.ots: anybody can check them, with no kunai."
  ;;
*) usage ;;
esac
