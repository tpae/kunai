#!/usr/bin/env bash
# Does this kunai open what older ones stored? For each revision named: build
# it, let its own binaries write a store (make-layout-fixture.sh), then read,
# check and go on with that store with the kunai of this checkout.
#   scripts/older-stores.sh <directory for the builds> [<revision>...]
# Without a revision: the last commit of each session that stored protocol 2 in
# one block store and has no fixture in the tests. A build takes minutes the
# first time and nothing after; the check itself takes seconds.
set -euo pipefail
export KUNAI_CALENDARS=off KUNAI_DISK_HIGH_WATER_PCT=100 # a store of a few KiB, whatever the disk holds
cd "$(dirname "$0")/.."
[ $# -ge 1 ] || { echo "usage: $0 <directory for the builds> [<revision>...]" >&2; exit 2; }
mkdir -p "$1"; AT=$(cd "$1" && pwd); shift
[ $# -gt 0 ] || set -- 9dee8dc4 c3ed368b 12b642bc 94706c84 75807747 # sessions 9, 10, 11, 12, 13
cargo build --quiet -p kunai-server -p kunai-cli
NOW=${CARGO_TARGET_DIR:-$PWD/target}/debug WORK=$(mktemp -d) SERVER=
cleanup() { [ -z "$SERVER" ] || kill "$SERVER" 2>/dev/null || true; rm -rf "$WORK"; }
trap cleanup EXIT
for R in "$@"; do
  B=$AT/$R
  if [ ! -x "$B/kunai-server" ]; then
    git worktree add --detach "$WORK/tree" "$R" >/dev/null 2>&1
    (cd "$WORK/tree" && CARGO_TARGET_DIR=$AT/target cargo build --quiet -p kunai-server -p kunai-cli 2>/dev/null)
    mkdir -p "$B"; cp "$AT/target/debug/kunai" "$AT/target/debug/kunai-server" "$B/"
    git worktree remove --force "$WORK/tree"
  fi
  S=$WORK/$R
  KUNAI_FIXTURE_BIN=$B KUNAI_FIXTURE_PORT=8097 scripts/make-layout-fixture.sh "$R" "$S" >/dev/null
  m() { python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$S/manifest.json" "$1"; }
  export KUNAI_DATA=$S/data KUNAI_BIND=127.0.0.1:8097 KUNAI_PUBLIC_URL=http://127.0.0.1:8097 KUNAI_INSTANCE=http://127.0.0.1:8097 KUNAI_CONFIG_DIR=$S/cli RUST_LOG=error
  mkdir -p "$KUNAI_CONFIG_DIR"; install -m 600 "$S/seed" "$KUNAI_CONFIG_DIR/seed"
  was=$(python3 -c 'import sqlite3,sys; print(sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version").fetchone()[0])' "$S/data/kunai.db")
  "$NOW/kunai-server" serve & SERVER=$!
  for _ in $(seq 100); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && break; sleep 0.1; done
  is() { [ "$2" = "$3" ] || { echo "FAIL $R: $1 is '$2', not '$3'" >&2; exit 1; }; }
  T=$(m text); F=$(m folder)
  is "the text" "$("$NOW/kunai" get "$T" 2>/dev/null)" two
  is "its first version" "$("$NOW/kunai" get "$T" --version 1 2>/dev/null)" one
  is "the link" "$(curl -sf "$KUNAI_INSTANCE/s/$(m used)")" two
  is "the folder" "$("$NOW/kunai" get "$KUNAI_INSTANCE/p/$F/files/sub/main.rs" 2>/dev/null | tr '\n' ' ')" "fn main() {} more "
  for p in "$T" "$F" "$(m cut)"; do "$NOW/kunai" verify "$p" >/dev/null 2>&1 || { echo "FAIL $R: $p does not verify" >&2; exit 1; }; done
  printf 'three\n' | "$NOW/kunai" update "$T" - >/dev/null 2>&1
  is "a new version, by the old link" "$(curl -sf "$KUNAI_INSTANCE/s/$(m used)")" three
  kill "$SERVER"; wait "$SERVER" 2>/dev/null || true; SERVER=
  "$NOW/kunai-server" fsck --read --all >"$WORK/fsck" 2>&1 || { echo "FAIL $R: fsck"; cat "$WORK/fsck"; exit 1; }
  echo "ok   $R ($(git log -1 --format=%s "$R" | cut -c1-60)): index $was, store layout $(cat "$S/data/store/meta/layout" 2>/dev/null || echo ?) now; read, verified, went on, fsck finds nothing"
done
