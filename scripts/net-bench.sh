#!/usr/bin/env bash
# What kunai takes when the server is far from the client and the object store
# is far from the server: every measurement of docs/bench/session-12.
#
#   scripts/net-bench.sh <label> [arguments of scripts/bench/net.py...]
#   scripts/net-bench.sh base --bin /root/bench-bin/base --parts pins,go --profiles 0,20 --stores local
#
# Three profiles: no delay (loopback), and a round trip of 20 ms and of 80 ms
# between client and server and between server and store (kunai-far). Two
# stores: the local disk and MinIO (scripts/minio.sh; KUNAI_MINIO_BIN).
# Adds to docs/bench/session-12/<label>.json; scripts/bench/net-table.py makes
# the table. KUNAI_BENCH_DIR (~/kunai-bench) keeps the repositories.
set -euo pipefail
cd "$(dirname "$0")/.."
LABEL=${1:?usage: scripts/net-bench.sh <label> [arguments]}; shift
DIR=${KUNAI_BENCH_DIR:-$HOME/kunai-bench}
mkdir -p "$DIR/work"
cargo build --release --locked -q -p kunai-tools
case " $* " in *" --bin "*) ;; *) cargo build --release --locked -q -p kunai-server -p kunai-cli --bins --example many-pins ;; esac
[ -d "$DIR/flask.git" ] || git clone -q --mirror https://github.com/pallets/flask "$DIR/flask.git"
# Branches and tags, as they are pushed to kunai, and nothing else: git would clone more than kunai was given.
if git --git-dir "$DIR/flask.git" for-each-ref --format='%(refname)' | grep -qv '^refs/heads/\|^refs/tags/'; then
  git --git-dir "$DIR/flask.git" for-each-ref --format='delete %(refname)' | grep -v ' refs/heads/\| refs/tags/' | git --git-dir "$DIR/flask.git" update-ref --stdin
  git --git-dir "$DIR/flask.git" repack -adq; git --git-dir "$DIR/flask.git" prune
fi
GO=215c4c3e561774392ce743a01070ba26e19f3103
if [ ! -e "$DIR/snap/medium/.complete-$GO" ]; then
  rm -rf "$DIR/src/medium" "$DIR/snap/medium"; mkdir -p "$DIR/snap/medium/files"
  git init -q "$DIR/src/medium"; git -C "$DIR/src/medium" fetch -q --depth 1 https://github.com/golang/go "$GO"
  echo '* -text -eol -ident -filter -working-tree-encoding' > "$DIR/src/medium/.git/info/attributes"
  git -C "$DIR/src/medium" read-tree "$GO"
  git -C "$DIR/src/medium" -c core.autocrlf=false checkout-index -q -a -f --prefix="$DIR/snap/medium/files/"
  touch "$DIR/snap/medium/.complete-$GO"
fi
export NODE_PATH=${NODE_PATH:-$(npm root -g)}
exec python3 -I -u scripts/bench/net.py --label "$LABEL" --dir "$DIR" "$@"
