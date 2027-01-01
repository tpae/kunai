#!/usr/bin/env bash
# Every automated check, in gates by subject. A gate ends with 0 only when all
# of it passed. Usage: scripts/verify.sh <gate>|all; without a gate it lists them.
# Requires Docker (offline Kubo), the wasm32 target, wasm-bindgen-cli, Node
# with Playwright, and the Python venv for the reference vectors
# (KUNAI_VECTOR_PYTHON, see crates/kunai-core/vectors/gen_vectors.py).
# KUNAI_KUBO_CONTAINER, KUNAI_KUBO_RPC_PORT and KUNAI_KUBO_GW_PORT move the
# offline Kubo, for a machine where the default ports are taken.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
step() { echo; echo "=== $*"; }

# cargo test, which must run something. cargo passes when a filter matches no
# test, so a test that is renamed or removed would leave its gate green. Here
# every filter after `--` must match a test that ran and passed; without
# filters at least one must have.
#   t <cargo test arguments> [-- <filter>...]
t() {
  local log=$TMP/cargo-test f n a args=() filters=()
  while [ $# -gt 0 ] && [ "$1" != -- ]; do args+=("$1"); shift; done
  [ $# -eq 0 ] || shift
  filters=("$@")
  # ${x[@]+...}: an empty array is an unset variable to the bash of macOS.
  if ! cargo test "${args[@]}" -- ${filters[@]+"${filters[@]}"} > "$log" 2>&1; then cat "$log"; return 1; fi
  # "test name ... ok"; a test that prints to stdout itself may split the line.
  sed -nE 's/^test (.*[^ ]) +\.\.\. ok$/\1/p' "$log" > "$log.ran"
  for f in ${filters[@]+"${filters[@]}"}; do
    grep -qF -- "$f" "$log.ran" || { echo "FAIL no test that ran matches \"$f\": cargo test ${args[*]} -- ${filters[*]}" >&2; return 1; }
  done
  n=$(wc -l < "$log.ran")
  [ "$n" -gt 0 ] || { echo "FAIL no test ran: cargo test ${args[*]}" >&2; return 1; }
  echo "ok   $n tests: cargo test ${args[*]}${filters:+ -- ${filters[*]}}"
}

# The same with offline Kubo, which the tests find through these variables.
# (scripts/kubo-offline.sh must be running.)
k() {
  KUNAI_TEST_KUBO=http://127.0.0.1:${KUNAI_KUBO_RPC_PORT:-5001} KUNAI_TEST_GATEWAY=http://127.0.0.1:${KUNAI_KUBO_GW_PORT:-8088} t "$@"
}

# The same with the blocks in the S3 store that scripts/minio.sh started.
s3store() { (eval "$(scripts/minio.sh env)"; t "$@"); }

# --- Fast: what CI runs for each pull request (.github/workflows/ci.yml).

lint() {
  step "Formatting, and clippy with warnings as errors"
  cargo fmt --all -- --check
  cargo fmt --manifest-path fuzz/Cargo.toml -- --check
  cargo clippy --quiet --workspace --all-targets --all-features -- -D warnings
  for f in scripts/*.sh; do bash -n "$f"; done
  echo "ok   formatted, no warnings"
}
deps() {
  step "Dependencies: advisories, licences, sources (docs/dependencies.md); every package here is under the MIT licence"
  command -v cargo-audit >/dev/null && command -v cargo-deny >/dev/null || cargo install --quiet --locked cargo-audit cargo-deny
  cargo audit --quiet
  cargo deny --log-level error check
  for d in . fuzz; do
    cargo metadata --format-version 1 --no-deps --manifest-path "$d/Cargo.toml" | python3 -c 'import json,sys
bad = [p["name"] for p in json.load(sys.stdin)["packages"] if p["license"] != "MIT"]
sys.exit("FAIL not under MIT: " + ", ".join(bad) if bad else 0)'
  done
}
debug() {
  step "Every test of every crate, in debug, without Kubo and with blocks on the local disk"
  t --workspace
}
docs() {
  step "The documents name files, settings, commands, metrics and tests that exist"
  scripts/docs-test.sh
}

# --- Slow: once a month in CI, and by hand before a release.

release() {
  step "Every test of every crate, in release (tests of the kill points are ignored, by name)"
  t --release --workspace
  grep -E "^test .* ignored" "$TMP/cargo-test"
}
web() {
  # What is committed is what the source produces.
  step "The WebAssembly modules build, and are the bytes that are committed"
  local files=(crates/kunai-server/static/kunai_wasm.js crates/kunai-server/static/kunai_wasm_bg.wasm
    crates/kunai-server/static/kunai_render_wasm.js crates/kunai-server/static/kunai_render_wasm_bg.wasm
    crates/kunai-server/static/kunai_pick_wasm.js crates/kunai-server/static/kunai_pick_wasm_bg.wasm)
  sha256sum "${files[@]}" > "$TMP/assets.before"
  scripts/build-web.sh >/dev/null
  sha256sum "${files[@]}" > "$TMP/assets.after"
  diff "$TMP/assets.before" "$TMP/assets.after"
  step "The reference vectors under wasm32"
  t -p kunai-core --target wasm32-unknown-unknown --test vectors
}
vectors() {
  step "The reference vectors, made again by a second implementation in Python"
  local py=${KUNAI_VECTOR_PYTHON:-python3}
  "$py" -I crates/kunai-core/vectors/gen_vectors.py > "$TMP/v2.json"
  diff -q "$TMP/v2.json" crates/kunai-core/vectors/v2.json
  "$py" -I crates/kunai-core/vectors/check_v4.py
  "$py" -I crates/kunai-core/vectors/gen_schema4.py | diff -q - crates/kunai-core/vectors/schema4.json
  t -p kunai-core --test vectors --test v4 --test layout4
  step "False positives of the secret scanner on real code"
  scripts/scan-corpus.sh
}
fuzz() {
  step "Every input that the fuzzers kept (docs/fuzzing.md)"
  (cd fuzz && t --no-default-features --test corpus)
  # Needs a nightly compiler and cargo-fuzz.
  step "Fuzzing: 30 seconds for each target"
  KUNAI_FUZZ_NEW=$(mktemp -d) scripts/fuzz.sh "${KUNAI_FUZZ_SECS:-30}"
}
kubo() {
  step "The server and git tests against offline Kubo"
  scripts/kubo-offline.sh start
  k -p kunai-server
  k -p kunai-cli --test git
  scripts/kubo-offline.sh stop
  step "Real binaries next to Kubo: no server at all, recovery, share links, rollback, Kubo stopped and paused"
  scripts/no-server-test.sh
  scripts/server-kubo-test.sh
  scripts/share-links-test.sh
  scripts/rollback-test.sh
  scripts/kubo-away.sh
  step "A stock Kubo told only a pin's name fetches every block from the block address, with packs off and on"
  scripts/stranger.sh
  KUNAI_STRANGER_PACKS=on scripts/stranger.sh
  step "The IPNS measurement tool reports injected faults exactly"
  scripts/ipns-measure-test.sh
}
s3() {
  step "The server and CLI tests with their blocks in an S3 store (MinIO), and with the index in a replica"
  scripts/minio.sh start
  (export KUNAI_LITESTREAM_BIN; KUNAI_LITESTREAM_BIN=$(scripts/litestream.sh); s3store -p kunai-server)
  s3store -p kunai-cli
  step "IPFS's gateway conformance tests, against the server and against the store's own address"
  (eval "$(scripts/minio.sh env)"; scripts/gateway-conformance.sh)
  scripts/minio.sh stop
}
browser() {
  step "Every browser test, in headless Chromium"
  scripts/browser-test.sh
  step "Pins that the instance publishes itself"
  scripts/official-test.sh
  # It takes times: nothing else should run on the machine.
  step "No page flickers, moves or is built twice, and what moves does so quietly"
  scripts/smooth.sh
}
deploy() {
  step "The image, and the Compose stack: exposure, the user, restart, backup and restore, logs (KUNAI_BUILD_CA behind a proxy that opens TLS)"
  scripts/docker-build.sh >/dev/null
  scripts/compose-test.sh
  step "The disk lost, with the replica; the alerts in a real Prometheus"
  scripts/compose-replica-test.sh
  scripts/alerts-test.sh
}
install() {
  step "The release scripts and both documented ways to install"
  scripts/install-test.sh
}
agents() {
  step "Nothing outlives kunai mcp, ten times over"
  for _ in $(seq 10); do t -p kunai-cli --test mcp; done
  step "The tools with the client of the protocol's authors; every command of docs/agents.md, with Claude Code and Codex"
  scripts/agents-test.sh
}
load() {
  step "10,000 pins of one seed: every target"
  scripts/many-pins.sh
  step "1 GiB through MinIO: upload, cut and resumed; what the server sends, holds and keeps; ranges"
  scripts/big-load.sh 1 s3 > /dev/null
  step "10,000 requests held by one server"
  scripts/waits-load.sh
}

GATES=(lint deps debug docs release web vectors fuzz kubo s3 browser deploy install agents load)

TMP=$(mktemp -d)
# Everything a gate puts into a temporary directory goes into this one, which
# is emptied after each gate, however its tests ended.
mkdir "$TMP/run"; export TMPDIR=$TMP/run
stopped() { [ -z "${WATCH:-}" ] || kill "$WATCH" 2>/dev/null || true; scripts/minio.sh stop; scripts/kubo-offline.sh stop >/dev/null 2>&1 || true; rm -rf "$TMP"; }
trap stopped EXIT

# The disk `all` needs with an empty target/ (scripts/README.md says how it was measured).
NEEDS_GB=25
free_mb() { df -Pm . | awk 'NR == 2 { print $4 }'; }
# What a gate leaves and no later one reads: its temporary files, the state of
# incremental builds, and the builds that one gate alone uses.
tidy() {
  rm -rf "${TMP:?}/run"; mkdir "$TMP/run"
  rm -rf target/debug/incremental target/release/incremental
  case "$1" in
    fuzz) rm -rf fuzz/target ;;
    install) rm -rf target/install-test ;;
  esac
}
all() {
  local have start least g
  # Said now, and not by gate load after two hours.
  python3 -c 'import socket; socket.gethostbyname("big.localhost")' 2>/dev/null || {
    echo 'big.localhost does not resolve here (systemd-resolved would do it): add "127.0.0.1 big.localhost" to /etc/hosts' >&2; exit 1; }
  have=$({ du -sm target fuzz/target 2>/dev/null || true; } | awk '{ n += $1 } END { print n + 0 }')
  start=$(free_mb)
  if [ $((start + have)) -lt $((NEEDS_GB * 1024)) ]; then
    echo "verify all needs $NEEDS_GB GB, and there are $((start / 1024)) GB free beside $((have / 1024)) GB of earlier builds" >&2; exit 1
  fi
  echo "$start" > "$TMP/least"
  (while sleep 5; do n=$(free_mb); [ "$n" -ge "$(cat "$TMP/least")" ] || echo "$n" > "$TMP/least"; done) & WATCH=$!
  for g in "$@"; do
    "$g"
    tidy "$g"
    echo "done $g: $(($(free_mb) / 1024)) GB free, $((SECONDS / 60)) min so far"
  done
  least=$(cat "$TMP/least")
  echo; echo "disk: $(((start - least) / 1024)) GB more than at the start at the most, beside $((have / 1024)) GB of earlier builds"
}

usage() { echo "usage: $0 <gate>|all, where a gate is one of: ${GATES[*]}" >&2; exit 2; }
[ $# -eq 1 ] || usage
case "$1" in
  all) all "${GATES[@]}" ;;
  *) [[ " ${GATES[*]} " == *" $1 "* ]] || usage; "$1" ;;
esac
echo; echo "verify $1: passed"
