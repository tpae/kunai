#!/usr/bin/env bash
# Write a data directory (index and local block store) as a kunai of protocol 2
# made it, for the tests that bring it up to date (tests/data.rs).
#
#   scripts/make-layout-fixture.sh <git revision> <output dir>
#
#   scripts/make-layout-fixture.sh 6dd90df crates/kunai-server/tests/fixtures/layout-1
#     index schema 6, store layout 1: the start of session 9
#
# KUNAI_FIXTURE_BIN names a directory with that revision's binaries, if they
# are built already. The seed is a throwaway test key.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
REV=${1:?usage: $0 <git revision> <output dir>}
OUT=${2:?usage: $0 <git revision> <output dir>}
mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
WORK=$(mktemp -d); PORT=${KUNAI_FIXTURE_PORT:-8093}; SERVER=
cleanup() { [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null; git worktree remove --force "$WORK/tree" >/dev/null 2>&1 || true; rm -rf "$WORK"; }
trap cleanup EXIT
BIN=${KUNAI_FIXTURE_BIN:-}
if [ -z "$BIN" ]; then
  git worktree add --detach "$WORK/tree" "$REV" >/dev/null
  (cd "$WORK/tree" && CARGO_TARGET_DIR=$WORK/target cargo build --quiet -p kunai-server -p kunai-cli)
  BIN=$WORK/target/debug
fi
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT KUNAI_INSTANCE=http://127.0.0.1:$PORT RUST_LOG=warn
export KUNAI_CONFIG_DIR=$WORK/cli
unset KUNAI_KUBO_API KUNAI_SEED
"$BIN/kunai-server" serve & SERVER=$!
for _ in $(seq 50); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && break; sleep 0.2; done
k() { "$BIN/kunai" "$@" 2>/dev/null; }
k key init >/dev/null

TEXT=$(printf 'one\n' | k publish -)                       # two versions, a link that was used, one that was not
printf 'two\n' | k update "$TEXT" - >/dev/null
USED=$(k share "$TEXT" --expires never); curl -sf "$USED" >/dev/null
UNUSED=$(k share "$TEXT" --expires never)
mkdir -p "$WORK/dir/sub"; echo '# Read me' > "$WORK/dir/README.md"; echo 'fn main() {}' > "$WORK/dir/sub/main.rs"; cp "$WORK/dir/README.md" "$WORK/dir/sub/same.md"
FOLDER=$(k publish "$WORK/dir")                            # a folder, updated, linked to an account
echo 'more' >> "$WORK/dir/sub/main.rs"; k update "$FOLDER" "$WORK/dir" >/dev/null
k claim "$FOLDER" >/dev/null
CUT=$(printf 'cut one\n' | k publish -)                    # its first version removed
printf 'cut two\n' | k update "$CUT" - >/dev/null
k unpin "$CUT" --version 1 >/dev/null
GONE=$(printf 'gone\n' | k publish -); k unpin "$GONE" >/dev/null
DENIED=$(printf 'denied\n' | k publish -); "$BIN/kunai-server" deny "${DENIED##*/}" --reason test >/dev/null
sleep 1
kill "$SERVER"; wait "$SERVER" 2>/dev/null || true; SERVER=

rm -rf "$OUT/data"; mkdir -p "$OUT/data"
python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("VACUUM INTO ?", (sys.argv[2],))' "$KUNAI_DATA/kunai.db" "$OUT/data/kunai.db"
cp -r "$KUNAI_DATA/store" "$OUT/data/store"
cp "$WORK/cli/seed" "$OUT/seed"
cat > "$OUT/manifest.json" <<EOF
{
  "revision": "$(git rev-parse --short "$REV")",
  "text": "${TEXT##*/}",
  "used": "${USED##*/}",
  "unused": "${UNUSED##*/}",
  "folder": "${FOLDER##*/}",
  "cut": "${CUT##*/}",
  "gone": "${GONE##*/}",
  "denied": "${DENIED##*/}"
}
EOF
echo "fixture from $(git rev-parse --short "$REV") written to $OUT"
