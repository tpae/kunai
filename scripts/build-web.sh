#!/usr/bin/env bash
# Rebuild the browser assets embedded in kunai-server:
#   static/kunai_wasm.js, static/kunai_wasm_bg.wasm  from crates/kunai-wasm
#   static/kunai_render_wasm*                        from crates/kunai-render-wasm
#   static/kunai_pick_wasm*                          from crates/kunai-pick-wasm
# The other scripts in static/ are plain modules, served as they are written.
# The outputs are committed, so building the server needs no wasm toolchain.
# Requires: rustup target wasm32-unknown-unknown, clang 18 (zstd is C),
# wasm-bindgen-cli matching the wasm-bindgen crate version.
#
# The bytes are the same on every machine with the same Rust and clang (D233, D318): the paths
# that panic messages carry are written without the machine's own directories,
# and nothing optional (wasm-opt was, once) takes part.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=crates/kunai-server/static
# Three modules: kunai_wasm (keys, sealing, trees, checks: on every page),
# kunai_render_wasm (the HTML renderer and sanitizer: pages that decrypt, and
# the preview) and kunai_pick_wasm (.gitignore rules: the folder chooser).
KUNAI_RUST_SRC="$(rustc --print sysroot)/lib/rustlib/src/rust=/rustc/$(rustc -vV | sed -n 's/^commit-hash: //p')"
export KUNAI_RUST_SRC KUNAI_ROOT=$PWD RUSTC_WRAPPER=$PWD/scripts/rustc-remap.sh
CLANG=${KUNAI_CLANG:-$(command -v clang-18 || command -v clang || true)}
case "$("${CLANG:-false}" --version 2>/dev/null | head -1)" in
  *"clang version 18."*) ;;
  *) echo "the committed files are built with clang 18: install it, or name it in KUNAI_CLANG" >&2; exit 1 ;;
esac
export CC_wasm32_unknown_unknown=$CLANG
# A directory of its own: cargo does not see the wrapper, and would take what
# another build left.
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target}/web
cargo build -p kunai-wasm -p kunai-render-wasm -p kunai-pick-wasm --target wasm32-unknown-unknown --profile wasm
for m in kunai_wasm kunai_render_wasm kunai_pick_wasm; do
  wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section --out-dir "$OUT" "$CARGO_TARGET_DIR/wasm32-unknown-unknown/wasm/$m.wasm"
done
ls -la "$OUT"
