#!/usr/bin/env bash
# Milestone gates. Each gate must pass before work on the next milestone
# starts. Usage: scripts/verify.sh 1|2|3|4|all
# Requires Docker (offline Kubo), the wasm32 target, wasm-bindgen-cli, Node
# with Playwright, and the Python venv for the reference vectors
# (KUNAI_VECTOR_PYTHON, see crates/kunai-core/vectors/gen_vectors.py).
set -euo pipefail
cd "$(dirname "$0")/.."
step() { echo; echo "=== $*"; }

m1() {
  step "M1: reference vectors regenerate identically from the Python reference"
  PY=${KUNAI_VECTOR_PYTHON:-python3}
  "$PY" -I crates/kunai-core/vectors/gen_vectors.py > "$TMP/v1.json"
  diff -q "$TMP/v1.json" crates/kunai-core/vectors/v1.json
  step "M1: kunai-core tests (native)"
  cargo test -p kunai-core --quiet
  step "M1: kunai-core vectors under wasm32 (Node)"
  cargo test -p kunai-core --target wasm32-unknown-unknown --test vectors
  step "M1: CID parity, IPNS acceptance, private pin round trip and revocation against offline Kubo"
  scripts/m1-offline.sh
}

m2() {
  step "M2: IPNS measurement tool runs offline (the real measurement is for a public server)"
  cargo build -q -p kunai-tools --bin kunai-ipns-measure
  M=target/debug/kunai-ipns-measure
  scripts/kubo-offline.sh start
  ( cd "$TMP"
    "$OLDPWD/$M" setup --pins 2 --offline
    "$OLDPWD/$M" run --offline --interval 2 --update 4 --republish 3 --duration 9 --gateway http://127.0.0.1:8088 --delegated http://127.0.0.1:9 --timeout 3
    "$OLDPWD/$M" summary | tee summary.txt
    grep -q . ipns-measure.csv )
  scripts/kubo-offline.sh stop
}

m3() {
  step "M3: server and CLI tests without Kubo"
  cargo test -q -p kunai-server -p kunai-cli
  step "M3: server tests against offline Kubo"
  scripts/kubo-offline.sh start
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 KUNAI_TEST_GATEWAY=http://127.0.0.1:8088 cargo test -q -p kunai-server
  scripts/kubo-offline.sh stop
  step "M3: real binaries end to end, including recovery"
  scripts/m3-e2e.sh
}

m4() {
  step "M4: committed WASM assets are reproducible from source"
  scripts/build-web.sh >/dev/null
  git diff --exit-code --stat -- crates/kunai-server/static/kunai_wasm.js crates/kunai-server/static/kunai_wasm_bg.wasm
  step "M4: kunai-core vectors under wasm32 (same bytes as native)"
  cargo test -p kunai-core --target wasm32-unknown-unknown --test vectors
  step "M4: keychain endpoint tests"
  cargo test -q -p kunai-core keychain
  cargo test -q -p kunai-server --test e2e keychain_endpoints
  step "M4: browser: publish from the page, passkey create and restore (headless Chromium)"
  scripts/browser-test.sh tests/browser/m4-passkey.cjs
}

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"; scripts/kubo-offline.sh stop >/dev/null 2>&1 || true' EXIT
case "${1:-all}" in
  1) m1 ;; 2) m2 ;; 3) m3 ;; 4) m4 ;;
  all) m1; m2; m3; m4 ;;
  *) echo "usage: $0 1|2|3|4|all" >&2; exit 2 ;;
esac
echo; echo "verify ${1:-all}: passed"
