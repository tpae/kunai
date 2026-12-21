#!/usr/bin/env bash
# Rebuild the browser assets embedded in kunai-server:
#   static/kunai_wasm.js, static/kunai_wasm_bg.wasm  from crates/kunai-wasm
#   static/kunai_render_wasm*                        from crates/kunai-render-wasm
#   static/editor.js                                 CodeMirror 6 bundle from web/
# The outputs are committed, so building the server needs neither a wasm
# toolchain nor Node. Requires: rustup target wasm32-unknown-unknown,
# wasm-bindgen-cli matching the wasm-bindgen crate version, Node 20+.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=crates/kunai-server/static
# Two modules: kunai_wasm (everything but rendering, loaded on every page) and
# kunai_render_wasm (the HTML renderer and sanitizer, loaded only by pages
# that decrypt in the browser).
cargo build -p kunai-wasm -p kunai-render-wasm --target wasm32-unknown-unknown --profile wasm
for m in kunai_wasm kunai_render_wasm; do
  wasm-bindgen --target web --no-typescript --out-dir "$OUT" "target/wasm32-unknown-unknown/wasm/$m.wasm"
done
if [ -d web ]; then
  META=$(mktemp)
  (cd web && npm ci --silent --no-audit --no-fund \
    && npx esbuild editor-src.js --bundle --minify --format=esm --legal-comments=none --metafile="$META" --outfile="../$OUT/editor.js" \
    && node licenses.cjs "$META" > "../$OUT/editor.js.licenses.txt")
  rm -f "$META"
fi
if command -v wasm-opt >/dev/null || [ -x web/node_modules/.bin/wasm-opt ]; then
  OPT=$(command -v wasm-opt || echo web/node_modules/.bin/wasm-opt)
  for m in kunai_wasm kunai_render_wasm; do
    "$OPT" -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals "$OUT/${m}_bg.wasm" -o "$OUT/${m}_bg.wasm"
  done
fi
ls -la "$OUT"
