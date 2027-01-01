#!/usr/bin/env bash
# SHA256SUMS of a release, for everything in <directory> (.github/workflows/release.yml).
# The first line names the version, so that an old release cannot be passed off as another.
#   scripts/release-sums.sh <directory>
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# = 1 ] && [ -d "$1" ] || { echo "usage: $0 <directory>" >&2; exit 2; }
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sum() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
cd "$1"
rm -f SHA256SUMS
S=$(sum -- *)
printf 'version %s\n%s\n' "$V" "$S" > SHA256SUMS
