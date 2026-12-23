#!/usr/bin/env bash
# Publish an instance's official pins: the welcome page, the CLI guide and
# About, from docs/official/, filled in for that instance. Writes the file
# that KUNAI_OFFICIAL names. Run it again after the guides change: pins whose
# text differs get a new version, the others are left alone. Each has a share
# link with no end, which the file keeps and visitors read it by.
#
#   KUNAI_PUBLIC_URL=https://pins.example KUNAI_CONTACT_EMAIL=... \
#     scripts/official-pins.sh /etc/kunai/official.toml
#
# Uses the settings the server runs with (KUNAI_PUBLIC_URL,
# KUNAI_CONTACT_EMAIL, KUNAI_INSTALL_COMMAND, KUNAI_PLANS) for the text, and
# the CLI's key (KUNAI_SEED, or the key file) to sign. That key is the
# operator's: keep it off the server. Any instance can be named with
# KUNAI_INSTANCE; the default is KUNAI_PUBLIC_URL.
set -euo pipefail
FILE=${1:?usage: official-pins.sh <official.toml>}
: "${KUNAI_PUBLIC_URL:?set KUNAI_PUBLIC_URL as the server has it}"
export KUNAI_INSTANCE=${KUNAI_INSTANCE:-$KUNAI_PUBLIC_URL}
AUTHOR=${KUNAI_OFFICIAL_AUTHOR:-Kunai}
SERVER=${KUNAI_SERVER_BIN:-kunai-server}
CLI=${KUNAI_CLI:-kunai}
DIR=$(mktemp -d)
trap 'rm -rf "$DIR"' EXIT
"$SERVER" guides "$DIR"

# The value of a key ("pin" or "link") that a slug has in the file, if any.
value_of() {
  [ -f "$FILE" ] || return 0
  awk -v want="$1" -v key="$2" -F'"' '/^\[\[pin\]\]/ {slug=""} /^slug/ {slug=$2} $1 ~ "^" key " *= *$" {if (slug == want) print $2}' "$FILE"
}

for slug in welcome cli about; do
  text=$DIR/$slug.md
  pin=$(value_of "$slug" pin)
  link=$(value_of "$slug" link)
  if [ -z "$pin" ]; then
    pin=$("$CLI" --json publish --lang markdown --title "$slug.md" "$text" | sed -n 's/.*"pin": *"\([^"]*\)".*/\1/p')
    [ -n "$pin" ] || { echo "$slug: not published" >&2; exit 1; }
    echo "$slug.md: published $pin" >&2
  elif [ "$("$CLI" get "$KUNAI_INSTANCE/p/$pin"; echo x)" = "$(cat "$text"; echo x)" ]; then
    echo "$slug.md: unchanged" >&2
  else
    "$CLI" update --lang markdown --title "$slug.md" "$KUNAI_INSTANCE/p/$pin" "$text" >/dev/null
    echo "$slug.md: new version of $pin" >&2
  fi
  # A link that was revoked, or that a file from before links lacks, is made anew.
  if [ -z "$link" ] || ! "$CLI" get "$link" >/dev/null 2>&1; then
    link=$("$CLI" --json share --expires never --label "Official: $slug.md" "$KUNAI_INSTANCE/p/$pin" | sed -n 's/.*"link": *"\([^"]*\)".*/\1/p')
    [ -n "$link" ] || { echo "$slug: no share link" >&2; exit 1; }
  fi
  printf '[[pin]]\nslug = "%s"\nname = "%s.md"\npin = "%s"\nlink = "%s"\nauthor = "%s"\n\n' "$slug" "$slug" "$pin" "$link" "$AUTHOR" >> "$DIR/out.toml"
done
# Pins the operator added by hand, under no slug, are kept.
if [ -f "$FILE" ]; then
  awk 'function out() { if (block != "" && block !~ /\nslug/) printf "%s", block } /^\[\[pin\]\]/ {out(); block=""; on=1} on {block = block $0 "\n"} END {out()}' "$FILE" >> "$DIR/out.toml"
fi
mkdir -p "$(dirname "$FILE")"
cat "$DIR/out.toml" > "$FILE.new"
mv "$FILE.new" "$FILE"
echo "wrote $FILE. Start kunai-server with KUNAI_OFFICIAL=$FILE, or restart it if it runs with it already." >&2
