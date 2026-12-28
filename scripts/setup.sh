#!/usr/bin/env bash
# Install every tool a fresh sandbox needs to build kunai and run
# scripts/verify.sh, scripts/browser-test.sh and scripts/scale-test.sh.
# Idempotent; safe to run again. Run as root (or with sudo available) on a
# Debian or Ubuntu image that already has Rust (rustup), Node 20+ and Docker
# installed; see README.md, "Sandbox notes", for what each step is for.
#
#   scripts/setup.sh            install
#   eval "$(scripts/setup.sh --env)"   only print the environment to export
set -euo pipefail
cd "$(dirname "$0")/.."

VENV=${KUNAI_VENV:-$HOME/.cache/kunai-vectors-venv}
WASM_BINDGEN=0.2.130   # must match the wasm-bindgen crate in crates/kunai-wasm
KUBO_IMAGE=${KUNAI_KUBO_IMAGE:-ipfs/kubo:v0.41.0}

env_lines() {
  echo "export KUNAI_VECTOR_PYTHON=$VENV/bin/python"
  # Behind a TLS-intercepting proxy, the Docker build needs the proxy's CA.
  for ca in /root/.ccr/ca-bundle.crt /etc/ssl/certs/ca-certificates.crt; do
    if [ -f "$ca" ]; then echo "export KUNAI_BUILD_CA=$ca"; break; fi
  done
}
if [ "${1:-}" = "--env" ]; then env_lines; exit 0; fi

need() { command -v "$1" >/dev/null || { echo "missing: $1 ($2)" >&2; exit 1; }; }
need cargo "install Rust with rustup"
need rustup "install Rust with rustup"
need node "install Node 20 or later"
need npm "comes with Node"
need docker "install Docker; the daemon may need starting by hand, see README.md"
need curl "apt-get install curl"
need python3 "apt-get install python3 python3-venv"
if ! command -v strace >/dev/null; then # crates/kunai-server/tests/durable.rs
  echo "== strace"; apt-get update -qq && apt-get install -y -qq strace >/dev/null
fi
if ! command -v ssh-keygen >/dev/null; then # signatures of releases, scripts/install-test.sh
  echo "== OpenSSH's client"; apt-get update -qq && apt-get install -y -qq openssh-client >/dev/null
fi

if ! command -v clang-18 >/dev/null; then # zstd for the browser, scripts/build-web.sh
  echo "== clang 18"; apt-get update -qq && apt-get install -y -qq clang-18 >/dev/null
fi

echo "== Rust: the wasm32 target"
rustup target add wasm32-unknown-unknown

echo "== wasm-bindgen-cli $WASM_BINDGEN (wasm-bindgen and the wasm32 test runner)"
if ! wasm-bindgen --version 2>/dev/null | grep -q " $WASM_BINDGEN$"; then
  cargo install --locked wasm-bindgen-cli --version "$WASM_BINDGEN"
fi

echo "== Python venv for the independent test-vector generator (cbor2, PyNaCl, zstandard)"
if [ ! -x "$VENV/bin/python" ]; then python3 -m venv "$VENV"; fi
"$VENV/bin/pip" install -q cbor2 PyNaCl zstandard

echo "== Playwright for the browser tests"
if ! NODE_PATH=$(npm root -g) node -e "require('playwright')" 2>/dev/null; then
  npm install -g playwright
  npx playwright install --with-deps chromium
fi

echo "== Docker: the daemon and the offline Kubo image"
if ! docker info >/dev/null 2>&1; then
  echo "   starting dockerd (no init system in this sandbox)"
  nohup dockerd >/tmp/dockerd.log 2>&1 &
  for _ in $(seq 30); do docker info >/dev/null 2>&1 && break; sleep 1; done
fi
docker image inspect "$KUBO_IMAGE" >/dev/null 2>&1 || docker pull "$KUBO_IMAGE"
docker compose version >/dev/null 2>&1 || echo "warning: docker compose is missing; scripts/compose-test.sh needs it" >&2

echo
echo "Done. Export these before scripts/verify.sh:"
env_lines
