#!/usr/bin/env bash
# Build `kunai` and `git-remote-kunai` for the targets given, as the archives
# of a release, with their checksums (.github/workflows/release.yml).
#   scripts/release-build.sh <directory> <target>...
# Linux targets are static (musl) and cross-compile from any Linux with zig;
# macOS targets need a Mac.
#   pip install ziglang==0.17.1 cargo-zigbuild==0.25.1
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# -ge 2 ] || { echo "usage: $0 <directory> <target>..." >&2; exit 2; }
mkdir -p "$1"; OUT=$(cd "$1" && pwd); shift
sum() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target}
# The same source gives the same bytes wherever it is checked out.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$PWD=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct); export SOURCE_DATE_EPOCH
for T in "$@"; do
  rustup target add "$T" >/dev/null 2>&1 || true
  case "$T" in *-linux-musl) BUILD="cargo zigbuild" ;; *) BUILD="cargo build" ;; esac
  $BUILD --quiet --locked --release -p kunai-cli --bins --target "$T"
  D=$(mktemp -d)
  cp "$TARGET_DIR/$T/release/kunai" "$TARGET_DIR/$T/release/git-remote-kunai" README.md CHANGELOG.md LICENSE "$D"
  case "$T" in
    *-linux-musl)
      # A static program names no other to load it.
      for b in kunai git-remote-kunai; do
        if readelf -l "$D/$b" | grep -q INTERP; then echo "FAIL $T/$b is not static" >&2; exit 1; fi
      done
      TAR=(tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH") ;;
    *) TAR=(tar) ;;
  esac
  (cd "$D" && "${TAR[@]}" -cf - CHANGELOG.md LICENSE README.md git-remote-kunai kunai) | gzip -n > "$OUT/kunai-$T.tar.gz"
  rm -rf "$D"
  (cd "$OUT" && sum "kunai-$T.tar.gz" > "kunai-$T.tar.gz.sha256")
  echo "ok   kunai-$T.tar.gz ($(wc -c < "$OUT/kunai-$T.tar.gz") bytes)"
done
