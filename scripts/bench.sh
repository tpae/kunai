#!/usr/bin/env bash
# Benchmark kunai against git on real repositories (docs/performance.md).
#
#   scripts/bench.sh <label> [small|medium|large]...
#
# Fetches each repository as a snapshot at one pinned commit (shallow, so no
# history), starts a fresh kunai-server with a fresh offline Kubo in Docker and
# a local git server over HTTP, runs every operation several times through the
# real binaries, and writes every sample to docs/bench/<label>/<name>.json.
# scripts/bench/tables.py turns those into the tables of docs/performance.md.
#
# KUNAI_BENCH_DIR     where snapshots and working files live (default ~/kunai-bench)
# KUNAI_BENCH_RUNS    runs per operation (default 5; 3 for the large repository)
# KUNAI_BENCH_ARGS    more arguments for scripts/bench/bench.py, for example
#                     "--transfers stream,per-block" or "--instance https://…"
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
LABEL=${1:?usage: scripts/bench.sh <label> [small|medium|large]...}
shift
[ $# -gt 0 ] || set -- small medium large
DIR=${KUNAI_BENCH_DIR:-$HOME/kunai-bench}
mkdir -p "$DIR/src" "$DIR/snap" "$DIR/work"

repo() {
  case "$1" in
    small)  echo "https://github.com/pallets/flask 49943b5a94413a530761350f04e896f76e8d620e 5" ;;
    medium) echo "https://github.com/golang/go 215c4c3e561774392ce743a01070ba26e19f3103 5" ;;
    large)  echo "https://github.com/rust-lang/rust a57d4202f7a8b4200eda0f7ea5c43b8a0a85e943 3" ;;
    *) echo "unknown repository $1 (small, medium, large)" >&2; exit 2 ;;
  esac
}

# The files of one commit, without .git. A checkout, not an archive: the
# files exactly as the repository stores them.
snapshot() {
  local name=$1 url=$2 commit=$3
  [ -e "$DIR/snap/$name/.complete-$commit" ] && return
  if ! git -C "$DIR/src/$name" cat-file -e "$commit^{tree}" 2>/dev/null; then
    rm -rf "$DIR/src/$name"
    git init -q "$DIR/src/$name"
    git -C "$DIR/src/$name" fetch -q --depth 1 "$url" "$commit"
  fi
  rm -rf "$DIR/snap/$name"
  mkdir -p "$DIR/snap/$name/files"
  # Exact bytes: no line-ending or keyword conversion from .gitattributes.
  mkdir -p "$DIR/src/$name/.git/info"
  echo '* -text -eol -ident -filter -working-tree-encoding' > "$DIR/src/$name/.git/info/attributes"
  git -C "$DIR/src/$name" read-tree "$commit"
  git -C "$DIR/src/$name" -c core.autocrlf=false checkout-index -q -a -f --prefix="$DIR/snap/$name/files/"
  touch "$DIR/snap/$name/.complete-$commit"
}

cargo build --release --locked -q -p kunai-server -p kunai-cli -p git-remote-kunai -p kunai-tools
for name in "$@"; do
  read -r url commit runs <<<"$(repo "$name")"
  snapshot "$name" "$url" "$commit"
  # shellcheck disable=SC2086
  python3 -I scripts/bench/bench.py --snapshot "$DIR/snap/$name/files" --name "$name" --source "$url@$commit" \
    --label "$LABEL" --runs "${KUNAI_BENCH_RUNS:-$runs}" --work "$DIR/work" \
    --out "$ROOT/docs/bench/$LABEL/$name.json" ${KUNAI_BENCH_ARGS:-}
done
