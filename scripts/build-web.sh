#!/usr/bin/env bash
# Rebuild the browser assets embedded in kunai-server:
#   static/kunai_wasm.js, static/kunai_wasm_bg.wasm  from crates/kunai-wasm
#   static/kunai_render_wasm*                        from crates/kunai-render-wasm
#   static/kunai_pick_wasm*                          from crates/kunai-pick-wasm
# The other scripts in static/ are plain modules, served as they are written.
# The outputs are committed, so building the server needs no wasm toolchain.
# Requires: rustup target wasm32-unknown-unknown,
# wasm-bindgen-cli matching the wasm-bindgen crate version.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=crates/kunai-server/static
# Three modules: kunai_wasm (keys, sealing, trees, checks: on every page),
# kunai_render_wasm (the HTML renderer and sanitizer: pages that decrypt, and
# the preview) and kunai_pick_wasm (.gitignore rules: the folder chooser).
cargo build -p kunai-wasm -p kunai-render-wasm -p kunai-pick-wasm --target wasm32-unknown-unknown --profile wasm
for m in kunai_wasm kunai_render_wasm kunai_pick_wasm; do
  wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section --out-dir "$OUT" "target/wasm32-unknown-unknown/wasm/$m.wasm"
done
if command -v wasm-opt >/dev/null; then
  for m in kunai_wasm kunai_render_wasm kunai_pick_wasm; do
    wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals "$OUT/${m}_bg.wasm" -o "$OUT/${m}_bg.wasm"
  done
fi
ls -la "$OUT"
