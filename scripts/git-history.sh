#!/usr/bin/env bash
# Long histories through the git bridge: one repository that grows by
# pushes to 500, 1,000, 2,500 and 5,000 commits. At each size: the push that
# got there, a clone, a push of one commit, and a fetch of it.
#   scripts/git-history.sh [port] [sizes...]
# KUNAI_ROUND_TRIP_MS puts the server that far away.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
PORT=${1:-8340}; shift || true
SIZES=("$@"); [ ${#SIZES[@]} -gt 0 ] || SIZES=(500 1000 2500 5000)
cargo build --quiet --release -p kunai-server -p kunai-cli
export PATH="$PWD/target/release:$PATH"
W=$(mktemp -d "${KUNAI_LOAD_DIR:-${TMPDIR:-/tmp}}/history.XXXX")
trap 'kill ${PID:-} ${PROXY:-} 2>/dev/null || true; rm -rf "$W"' EXIT
AT=$PORT
[ -z "${KUNAI_ROUND_TRIP_MS:-}" ] || AT=$((PORT + 2))
PID=$(scripts/load-server.sh "$W/server" "$PORT" "KUNAI_PUBLIC_URL=http://127.0.0.1:$AT")
if [ "$AT" != "$PORT" ]; then
  python3 scripts/slow-proxy.py "$AT" "$PORT" "$(python3 -c "print($KUNAI_ROUND_TRIP_MS / 2)")" >/dev/null 2>&1 & PROXY=$!
  sleep 0.5
fi
PORT=$AT
export HOME=$W/home KUNAI_INSTANCE=http://127.0.0.1:$PORT GIT_CONFIG_NOSYSTEM=1
KUNAI_SEED=$(python3 -c 'import os,base64;print(base64.urlsafe_b64encode(os.urandom(32)).decode().rstrip("="))'); export KUNAI_SEED
mkdir -p "$HOME"
git config --global user.name t; git config --global user.email t@example.org
git config --global init.defaultBranch main; git config --global gc.auto 0

mkdir -p "$W/files"
python3 - "$W/files" <<'P'
import os, sys
for d in range(20):
    os.makedirs(f"{sys.argv[1]}/d{d}")
    for f in range(10):
        open(f"{sys.argv[1]}/d{d}/f{f}.txt", "w").write(f"file {d} {f}\n" * 40)
P
PIN=$(kunai publish "$W/files" | grep -oE 'k51[a-z0-9]+' | head -1)
URL=kunai://127.0.0.1:$PORT/$PIN
git clone -q "$URL" "$W/work"

commits() { # <n>: made with fast-import, one changed file each
  python3 - "$1" "$(git -C "$W/work" rev-list --count HEAD)" <<'P' | git -C "$W/work" fast-import --quiet --force
import sys
n, at = map(int, sys.argv[1:])
out = sys.stdout
for i in range(at, at + n):
    text = f"commit {i}\n" * 40
    msg = f"change {i}"
    out.write(f"commit refs/heads/main\ncommitter t <t@example.org> {1700000000 + i} +0000\ndata {len(msg)}\n{msg}\n")
    if i == at:
        out.write("from refs/heads/main^0\n")
    out.write(f"M 100644 inline d{i % 20}/f{i // 20 % 10}.txt\ndata {len(text)}\n{text}\n")
P
  git -C "$W/work" reset -q --hard
}
timed() { # <label> <command...>: seconds and peak memory of the largest process
  local l=$1; shift
  /usr/bin/env python3 - "$l" "$@" <<'P'
import resource, subprocess, sys, time
t = time.time()
p = subprocess.run(sys.argv[2:], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
s = time.time() - t
if p.returncode:
    print(p.stderr[-2000:]); sys.exit(f"{sys.argv[1]} failed")
print(f"  {sys.argv[1]:<22} {s:8.2f} s  {resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss // 1024:5} MiB", flush=True)
P
}
AT=1
git clone -q "$URL" "$W/follow"
for n in "${SIZES[@]}"; do
  commits $((n - AT))
  echo "$n commits:"
  timed "push of $((n - AT))" git -C "$W/work" push -q origin main
  timed "clone" git clone -q "$URL" "$W/clone"
  [ "$(git -C "$W/clone" rev-parse HEAD)" = "$(git -C "$W/work" rev-parse HEAD)" ] || { echo "the clone differs"; exit 1; }
  timed "fetch of $((n - AT))" git -C "$W/follow" fetch -q
  commits 1
  timed "push of 1" git -C "$W/work" push -q origin main
  timed "fetch of 1" git -C "$W/follow" fetch -q
  timed "fetch of nothing" git -C "$W/follow" fetch -q
  rm -rf "$W/clone"
  AT=$((n + 1))
done
