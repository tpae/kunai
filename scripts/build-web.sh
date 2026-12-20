#!/usr/bin/env bash
# Rebuild the browser assets embedded in kunai-server:
#   static/kunai_wasm.js, static/kunai_wasm_bg.wasm  from crates/kunai-wasm
#   static/editor.js                                 CodeMirror 6 bundle from web/
# The outputs are committed, so building the server needs neither a wasm
# toolchain nor Node. Requires: rustup target wasm32-unknown-unknown,
# wasm-bindgen-cli matching the wasm-bindgen crate version, Node 20+.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=crates/kunai-server/static
cargo build -p kunai-wasm --target wasm32-unknown-unknown --release
wasm-bindgen --target web --no-typescript --out-dir "$OUT" target/wasm32-unknown-unknown/release/kunai_wasm.wasm
if [ -d web ]; then
  (cd web && npm ci --silent && npx esbuild editor-src.js --bundle --minify --format=esm --legal-comments=linked --outfile="../$OUT/editor.js")
fi
if command -v wasm-opt >/dev/null || [ -x web/node_modules/.bin/wasm-opt ]; then
  OPT=$(command -v wasm-opt || echo web/node_modules/.bin/wasm-opt)
  "$OPT" -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals "$OUT/kunai_wasm_bg.wasm" -o "$OUT/kunai_wasm_bg.wasm"
fi
ls -la "$OUT"
