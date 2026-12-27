#!/usr/bin/env bash
# An existing repository pushed to a new pin with all of its history: the
# time of the push (in steps, to show how it grows with the commits, and
# whole), a clone against `git clone` of a local bare repository, a push of one
# commit, and what is stored against git's own size. Every ref and every
# commit ID is compared.
#   scripts/import-test.sh <repository or its URL> [port]
# Only branches and tags are taken.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
FROM=$1 PORT=${2:-8360}
cargo build --quiet --release -p kunai-server -p kunai-cli
export PATH="$PWD/target/release:$PATH"
W=$(mktemp -d "${KUNAI_LOAD_DIR:-${TMPDIR:-/tmp}}/import.XXXX")
trap 'kill ${PID:-} 2>/dev/null || true; rm -rf "$W"' EXIT
git clone -q --bare --no-local "$FROM" "$W/bare"
git --git-dir "$W/bare" repack -adq
export HOME=$W/home KUNAI_INSTANCE=http://127.0.0.1:$PORT GIT_CONFIG_NOSYSTEM=1
KUNAI_SEED=$(python3 -c 'import os,base64;print(base64.urlsafe_b64encode(os.urandom(32)).decode().rstrip("="))'); export KUNAI_SEED
mkdir -p "$HOME"
git config --global user.name t; git config --global user.email t@example.org; git config --global gc.auto 0
g() { git --git-dir "$W/bare" "$@"; }
MAIN=$(g symbolic-ref --short HEAD)
timed() { # <label> <command...>: seconds and peak memory of the largest process
  local l=$1; shift
  python3 - "$l" "$@" <<'P'
import resource, subprocess, sys, time
t = time.time()
p = subprocess.run(sys.argv[2:], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
s = time.time() - t
if p.returncode:
    print(p.stderr[-2000:]); sys.exit(f"{sys.argv[1]} failed")
print(f"  {sys.argv[1]:<34} {s:8.2f} s  {resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss // 1024:5} MiB", flush=True)
P
}
echo "$(g rev-list --all --count) commits, $(g rev-list --all --merges --count) merges, $(g tag | wc -l | tr -d ' ') tags, $(g branch | wc -l | tr -d ' ') branches"
PID=$(scripts/load-server.sh "$W/server" "$PORT")

if [ -z "${KUNAI_IMPORT_WHOLE_ONLY:-}" ]; then
  echo "in steps, along $MAIN:"
  STEPS=$(kunai new)
  g rev-list --first-parent --reverse "$MAIN" > "$W/line"
  ALL=$(g rev-list --count "$MAIN") had=0
  for part in 1 2 3 4; do
    # The commit on the first-parent line that has this share of the history.
    lo=1 hi=$(wc -l < "$W/line")
    while [ "$lo" -lt "$hi" ]; do
      mid=$(((lo + hi) / 2))
      [ "$(g rev-list --count "$(sed -n "${mid}p" "$W/line")")" -ge $((ALL * part / 4)) ] && hi=$mid || lo=$((mid + 1))
    done
    at=$(sed -n "${lo}p" "$W/line"); n=$(g rev-list --count "$at")
    timed "push of commits $((had + 1)) to $n" git --git-dir "$W/bare" push -q "$STEPS" "$at:refs/heads/$MAIN"
    had=$n
  done
fi
echo "at once:"
URL=$(kunai new)
timed "push of everything" git --git-dir "$W/bare" push -q "$URL" 'refs/heads/*:refs/heads/*' 'refs/tags/*:refs/tags/*'
python3 - "$W" "${URL##*/}" <<'P'
import glob, os, sqlite3, sys
w, pin = sys.argv[1:]
db = glob.glob(f"{w}/server/**/kunai.db", recursive=True)[0]
c = sqlite3.connect(db, timeout=30)
n, size = c.execute("SELECT count(*), sum(size) FROM held WHERE pin = ?", [pin]).fetchone()
git = sum(os.path.getsize(p) for p in glob.glob(f"{w}/bare/objects/pack/*.pack"))
print(f"  stored: {size / 2**20:.1f} MiB in {n} blocks; git's pack: {git / 2**20:.1f} MiB ({size / git:.1f} times)")
P
for i in 1 2 3; do
  timed "clone" git clone -q --mirror "$URL" "$W/mirror$i"
  timed "git clone of the bare repository" git clone -q --mirror "file://$W/bare" "$W/theirs$i"
done
timed "shallow clone" git clone -q --depth 1 "$URL" "$W/shallow"
diff <(g show-ref | sort) <(git --git-dir "$W/mirror1" show-ref | sort) || { echo "the refs differ"; exit 1; }
git --git-dir "$W/mirror1" fsck --full --strict 2>&1 | sort > "$W/fsck1" || true
g fsck --full --strict 2>&1 | sort > "$W/fsck0" || true
cmp "$W/fsck0" "$W/fsck1" || { diff "$W/fsck0" "$W/fsck1" | head; echo "git fsck says something else of the clone"; exit 1; }
echo "  every ref and object is the same; git fsck says the same of both ($(wc -l < "$W/fsck1" | tr -d ' ') lines)"
git clone -q "$URL" "$W/work"
for i in 1 2 3; do
  echo "$i" > "$W/work/new-file.txt"; git -C "$W/work" add -A; git -C "$W/work" commit -qm "one $i"
  timed "push of one commit" git -C "$W/work" push -q origin "$MAIN"
done
