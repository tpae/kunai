#!/bin/sh
# A rustc without this machine's directories in what it writes
# (scripts/build-web.sh, D233). A wrapper and not RUSTFLAGS: cargo makes crate
# names from those, and so the directories would be back, as a hash.
exec "$@" --remap-path-prefix="${CARGO_HOME:-$HOME/.cargo}=/cargo" --remap-path-prefix="$KUNAI_RUST_SRC" --remap-path-prefix="$KUNAI_ROOT=/kunai"
