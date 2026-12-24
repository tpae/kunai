#!/usr/bin/env bash
# What CHANGELOG.md says of a version, for its release. Fails unless the tag,
# Cargo.toml and CHANGELOG.md agree.   scripts/release-notes.sh v0.2.0
set -euo pipefail
cd "$(dirname "$0")/.."
V=${1#v}
HAVE=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[ "$V" = "$HAVE" ] || { echo "the tag says $V and Cargo.toml says $HAVE" >&2; exit 1; }
NOTES=$(awk -v v="## $V" '$0 == v || index($0, v " ") == 1 { on = 1; next } /^## / { on = 0 } on' CHANGELOG.md)
[ -n "${NOTES//[[:space:]]/}" ] || { echo "CHANGELOG.md has no section \"## $V\"" >&2; exit 1; }
echo "$NOTES"
