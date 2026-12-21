#!/usr/bin/env bash
# False-positive check for the secret scanner: scan a large body of real code
# (every crate source in the local cargo registry, and web/node_modules) and
# require that almost no file is flagged. Prints what was flagged.
# Usage: scripts/scan-corpus.sh [max-percent, default 0.5]
set -euo pipefail
cd "$(dirname "$0")/.."
MAX=${1:-0.5}
cargo build -q --release -p kunai-core --example scan-files
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
REG=${CARGO_HOME:-$HOME/.cargo}/registry/src
find -L "$REG" web/node_modules -type f \( -name '*.rs' -o -name '*.js' -o -name '*.ts' -o -name '*.md' \
  -o -name '*.toml' -o -name '*.json' -o -name '*.py' -o -name '*.yml' \) -size -1024k 2>/dev/null > "$TMP/files"
N=$(wc -l < "$TMP/files")
[ "$N" -gt 1000 ] || { echo "corpus too small ($N files): build the workspace first so the registry is populated"; exit 1; }
xargs -d '\n' target/release/examples/scan-files < "$TMP/files" > "$TMP/hits"
FLAGGED=$(cut -f2 "$TMP/hits" | sort -u | wc -l)
BYTES=$(xargs -d '\n' cat < "$TMP/files" | wc -c)
echo "scanned $N files ($((BYTES / 1000000)) MB); $FLAGGED flagged, $(wc -l < "$TMP/hits") findings:"
cut -f1,2 "$TMP/hits" | sed "s#$REG/[^/]*/##" | sort | uniq -c | sort -rn | head -20
awk -v f="$FLAGGED" -v n="$N" -v m="$MAX" 'BEGIN { p = 100 * f / n; printf "flagged %.3f%% of files (limit %s%%)\n", p, m; exit (p > m) }'
