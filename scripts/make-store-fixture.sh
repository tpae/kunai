#!/usr/bin/env bash
# Write a store as an older revision's own binaries make it, for the tests of
# kunai-cli (tests/stores.rs) that open it with this kunai.
#
#   scripts/make-store-fixture.sh 5a2ef11b crates/kunai-cli/tests/fixtures/schema-3
#   scripts/make-store-fixture.sh a6457572 crates/kunai-cli/tests/fixtures/schema-4
#
# KUNAI_FIXTURE_BIN names a directory with that revision's binaries, if they
# are built already. The seed and the links are of this throwaway key.
set -euo pipefail
cd "$(dirname "$0")/.."
REV=${1:?usage: $0 <git revision> <output dir>}
OUT=${2:?usage: $0 <git revision> <output dir>}
mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
WORK=$(mktemp -d); PORT=${KUNAI_FIXTURE_PORT:-8093}; SERVER=; CALENDAR=
cleanup() { for p in $SERVER $CALENDAR; do kill "$p" 2>/dev/null || true; done; git worktree remove --force "$WORK/tree" >/dev/null 2>&1 || true; rm -rf "$WORK"; }
trap cleanup EXIT
BIN=${KUNAI_FIXTURE_BIN:-}
if [ -z "$BIN" ]; then
  git worktree add --detach "$WORK/tree" "$REV" >/dev/null
  (cd "$WORK/tree" && CARGO_TARGET_DIR=$WORK/target cargo build --quiet -p kunai-server -p kunai-cli)
  BIN=$WORK/target/debug
fi
# Two calendars of our own that promise and never confirm.
python3 - "$((PORT + 1))" <<'PY' & CALENDAR=$!
import http.server, sys, threading
PORT = int(sys.argv[1])
class C(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        uri = b"http://127.0.0.1:%d" % self.server.server_port
        b = b"\x00\x83\xdf\xe3\x0d\x2e\xf9\x0c\x8e" + bytes([len(uri) + 1, len(uri)]) + uri
        self.send_response(200); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_GET(self): self.send_error(404)
    def log_message(self, *a): pass
threading.Thread(target=http.server.HTTPServer(("127.0.0.1", PORT + 1), C).serve_forever, daemon=True).start()
http.server.HTTPServer(("127.0.0.1", PORT), C).serve_forever()
PY
export KUNAI_CALENDARS=http://127.0.0.1:$((PORT + 1)),http://127.0.0.1:$((PORT + 2))
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT KUNAI_INSTANCE=http://127.0.0.1:$PORT RUST_LOG=warn
export KUNAI_CONFIG_DIR=$WORK/cli PATH=$BIN:$PATH
export GIT_AUTHOR_NAME=A GIT_AUTHOR_EMAIL=a@example.com GIT_COMMITTER_NAME=A GIT_COMMITTER_EMAIL=a@example.com GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
unset KUNAI_KUBO_API KUNAI_SEED
"$BIN/kunai-server" serve & SERVER=$!
for _ in $(seq 50); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && break; sleep 0.2; done
k() { "$BIN/kunai" "$@" 2>/dev/null; }
k key init >/dev/null

TEXT=$(printf 'one\n' | k publish - --title Notes)         # two versions, stamped by its link, which was used
printf 'two\n' | k update "$TEXT" - >/dev/null
TEXT_LINK=$(k share "$TEXT" --expires never); curl -sf "$TEXT_LINK" >/dev/null

D=$WORK/dir; mkdir -p "$D/docs"; echo '# Read me' > "$D/README.md"; echo 'inside' > "$D/docs/a.md"
seq 300000 > "$D/docs/long.txt"                            # a piece list, compressed
FOLDER=$(k publish "$D"); echo more >> "$D/docs/a.md"; k update "$FOLDER" "$D" >/dev/null
FOLDER_LINK=$(k share "$FOLDER" docs --expires never)      # a link to one path

R=$WORK/repo; git init -q -b main "$R"                     # branches, a merge, a signed-looking tag
( cd "$R"; echo a > a.txt; git add .; git commit -qm one; git checkout -qb dev; echo b > b.txt; git add .; git commit -qm two
  git checkout -q main; echo c > c.txt; git add .; git commit -qm three; git merge -q --no-ff -m merge dev; git tag -a v1 -m "first"
  git remote add k "$(k new)"; git push -q k main dev v1 )
REPO=$(cd "$R" && git remote get-url k)
REPO_LINK=$(k share "$REPO" --expires never)
DEV_LINK=$(k share "$REPO" --branch dev --expires never)   # follows a branch, which its grant says only sealed

KEYED=$(printf 'before\n' | k publish -)                   # re-keyed: a second epoch
k rekey "$KEYED" >/dev/null
LEFT=$(printf 'kept\n' | k publish -); printf 'cut\n' | k update "$LEFT" - >/dev/null
k unpin "$LEFT" --version 1 >/dev/null                     # its first version removed
MORE=
if k fork --help >/dev/null; then                          # an agent's fork, and a version that names a source
  OPEN=$(k share "$TEXT" --allow-fork --expires never)
  k key agent bot "$WORK/bot" >/dev/null
  FORK=$(k --agent bot fork "$OPEN" --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["pin"])')
  printf 'forked\n' | k --agent bot update "$FORK" - --source "$OPEN" >/dev/null
  FORK_LINK=$(k --agent bot share "$FORK" --expires never)
  MORE=$(printf ',\n  "open_link": "%s", "fork": "%s", "fork_link": "%s"' "$(basename "$OPEN")" "$FORK" "$(basename "$FORK_LINK")")
fi
sleep 1
kill "$SERVER"; wait "$SERVER" 2>/dev/null || true; SERVER=

rm -rf "$OUT/data"; mkdir -p "$OUT/data"
python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("VACUUM INTO ?", (sys.argv[2],))' "$KUNAI_DATA/kunai.db" "$OUT/data/kunai.db"
cp -r "$KUNAI_DATA/store" "$OUT/data/store"
cp "$WORK/cli/seed" "$OUT/seed"
last() { basename "$1"; }
cat > "$OUT/manifest.json" <<EOF
{
  "revision": "$REV",
  "origin": "$KUNAI_INSTANCE",
  "text": "$(last "$TEXT")", "text_link": "$(last "$TEXT_LINK")",
  "folder": "$(last "$FOLDER")", "folder_link": "$(last "$FOLDER_LINK")",
  "repo": "$(last "$REPO")", "repo_link": "$(last "$REPO_LINK")", "dev_link": "$(last "$DEV_LINK")",
  "keyed": "$(last "$KEYED")", "left": "$(last "$LEFT")",
  "main": "$(git -C "$R" rev-parse main)", "dev": "$(git -C "$R" rev-parse dev)"$MORE
}
EOF
echo "fixture from $REV written to $OUT"
