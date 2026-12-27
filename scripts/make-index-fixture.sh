#!/usr/bin/env bash
# Build an index with an older kunai-server, for tests of how a newer one
# takes it.
#
# Only for revisions before protocol 2 (session 6). The scenario below drives
# the CLI of those revisions: `--public`, `alias`, links with a key. A current
# build has none of that, so this script cannot make a fixture of the current
# schema, and a fixture of protocol 2 would need a scenario of its own. It is
# kept because it says exactly how index-v2 was made: that fixture now tests
# that kunai-server refuses the index of a protocol 1 kunai and leaves it alone
# (`an_index_made_by_an_older_kunai_is_refused`).
#
#   scripts/make-index-fixture.sh <git revision> <output dir>
#
# Checks the revision out in a temporary git worktree, builds its server and
# CLI, runs a fixed scenario against it (no Kubo), and writes the server's
# data directory (kunai.db and the local block store), the two test seeds
# and a manifest.json of the links the scenario made. The scenario only
# uses features every revision since milestone 7 has, and avoids the
# shared-block unpins that schema 0 got wrong, so the fixture is a healthy
# index to migrate. The seeds are throwaway test keys.
#
# Fixtures made with it so far (index-v0 and index-v1 were retired, D73):
#   scripts/make-index-fixture.sh e943c11 crates/kunai-server/tests/fixtures/index-v0 (schema 0)
#   scripts/make-index-fixture.sh 5d13e9f crates/kunai-server/tests/fixtures/index-v1 (schema 1)
#   scripts/make-index-fixture.sh f92edb4 crates/kunai-server/tests/fixtures/index-v2 (schema 2)
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
REV=${1:?usage: $0 <git revision> <output dir>}
OUT=${2:?usage: $0 <git revision> <output dir>}
OUT=$(mkdir -p "$OUT" && cd "$OUT" && pwd)
WORK=$(mktemp -d)
TREE=$WORK/tree
PORT=${KUNAI_FIXTURE_PORT:-8093}
SERVER=
cleanup() {
  [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null
  git worktree remove --force "$TREE" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT
git worktree add --detach "$TREE" "$REV" >/dev/null
# Share the build cache with this checkout: only changed crates rebuild.
(cd "$TREE" && CARGO_TARGET_DIR=$WORK/target cargo build --quiet -p kunai-server -p kunai-cli)
BIN=$WORK/target/debug
"$BIN/kunai" publish --help | grep -q -- --public || { echo "$REV is protocol 2 or later: this script only makes fixtures of older revisions" >&2; exit 1; }

export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT
export KUNAI_INSTANCE=http://127.0.0.1:$PORT RUST_LOG=warn
unset KUNAI_KUBO_API
$BIN/kunai-server serve & SERVER=$!
for _ in $(seq 50); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && break; sleep 0.2; done

A() { KUNAI_CONFIG_DIR=$WORK/cli-a $BIN/kunai --json "$@"; }
B() { KUNAI_CONFIG_DIR=$WORK/cli-b $BIN/kunai --json "$@"; }
field() { sed -n "s/.*\"$1\": \"\{0,1\}\([^\",]*\)\"\{0,1\}.*/\1/p" | head -1; }
A key init >/dev/null; B key init >/dev/null

# 1. A private pin with a share link.
PRIV=$(printf 'private text\n' | A publish -)
PRIV_LINK=$(echo "$PRIV" | field link)
# 2. A public pin whose versions repeat: A, B, A.
REP=$(printf 'A\n' | A publish --public --title Repeats -)
REP_LATEST=$(echo "$REP" | field latest)
printf 'B\n' | A update "$REP_LATEST" - >/dev/null
printf 'A\n' | A update "$REP_LATEST" - >/dev/null
REP_ALIAS=$(A alias "$REP_LATEST" | field alias)
# 3. The same public text under two keys.
SHARED_A=$(printf 'same text\n' | A publish --public - | field latest)
SHARED_B=$(printf 'same text\n' | B publish --public - | field latest)
# 4. A single version unpinned (unique content), and a whole pin unpinned.
ONE=$(printf 'x1\n' | A publish --public - | field latest)
printf 'x2\n' | A update "$ONE" - >/dev/null
A unpin "$ONE" --version 1 >/dev/null
GONE=$(printf 'gone\n' | A publish --public - | field latest)
A unpin "$GONE" >/dev/null
# 5. A denied pin.
DENIED=$(printf 'denied\n' | B publish --public - | field latest)
kill $SERVER; wait $SERVER 2>/dev/null || true; SERVER=
$BIN/kunai-server deny "${DENIED##*/}" --reason fixture >/dev/null

rm -rf "$OUT"/data "$OUT"/seed-a "$OUT"/seed-b
# A consistent single-file copy of the database (no -wal/-shm).
mkdir -p "$OUT/data"
sqlite3 "$KUNAI_DATA/kunai.db" "VACUUM INTO '$OUT/data/kunai.db'" 2>/dev/null \
  || python3 -c "import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute(\"VACUUM INTO '\" + sys.argv[2] + \"'\")" "$KUNAI_DATA/kunai.db" "$OUT/data/kunai.db"
cp -r "$KUNAI_DATA/store" "$OUT/data/store"
cp "$WORK/cli-a/seed" "$OUT/seed-a"
cp "$WORK/cli-b/seed" "$OUT/seed-b"
OLD=http://127.0.0.1:$PORT
cat > "$OUT/manifest.json" <<EOF
{
  "revision": "$(git rev-parse --short "$REV")",
  "base": "$OLD",
  "private_link": "$PRIV_LINK",
  "repeats": "$REP_LATEST",
  "repeats_alias": "$REP_ALIAS",
  "shared_a": "$SHARED_A",
  "shared_b": "$SHARED_B",
  "one_version_unpinned": "$ONE",
  "unpinned": "$GONE",
  "denied": "$DENIED"
}
EOF
echo "fixture from $(git rev-parse --short "$REV") written to $OUT"
