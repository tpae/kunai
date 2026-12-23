#!/usr/bin/env bash
# Milestone 6, CLI side: secret scanning before public publishes, the seed
# text format (and old key files), and share-link rotation seen from curl.
# The browser side is tests/browser/m6-private.cjs.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_E2E_PORT:-8092}
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT
export KUNAI_KUBO_API=http://127.0.0.1:5001 KUNAI_KUBO_OFFLINE=true RUST_LOG=warn
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
unset KUNAI_SEED
scripts/kubo-offline.sh start
SERVER=
cleanup() { [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null; scripts/kubo-offline.sh stop; rm -rf "$WORK"; }
trap cleanup EXIT
$BIN/kunai-server serve & SERVER=$!
for _ in $(seq 50); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && break; sleep 0.2; done
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; exit 1; }

# Fake credentials, built at run time so this file itself scans clean.
AWS="AKIA$(printf 'Q%.0s' $(seq 16))"
ANT="sk-ant-api03-$(printf 'Z%.0s' $(seq 60))"
SECRET=$WORK/secret.env; printf 'export AWS_ACCESS_KEY_ID=%s\nANTHROPIC_API_KEY=%s\n' "$AWS" "$ANT" > "$SECRET"

# Key file: new files carry the prefix; a bare base64url file still loads.
$BIN/kunai key init >/dev/null 2>&1
grep -q '^kunai-seed-v1:' "$KUNAI_CONFIG_DIR/seed" && pass "new key file is kunai-seed-v1:<b64url>" || fail "key file format"
[ "$($BIN/kunai key export)" = "$(cat "$KUNAI_CONFIG_DIR/seed")" ] && pass "key export prints the same text" || fail export

# Public publish with a secret: refused, nothing uploaded, both lines named.
OUT=$($BIN/kunai publish --public "$SECRET" 2>&1) && fail "public publish with a secret should be refused"
echo "$OUT" | grep -q 'line 1 looks like a AWS access key ID' && echo "$OUT" | grep -q 'line 2 looks like a Anthropic API key' \
  && pass "publish --public refuses and names each line" || fail "warning text: $OUT"
echo "$OUT" | grep -q -- '--allow-secrets' || fail "no hint"
echo "$OUT" | grep -q "$AWS" && fail "warning echoes the secret"
pass "the warning does not echo the secret"
# A private pin with the same text is the intended use: no refusal.
PRIV=$($BIN/kunai publish "$SECRET" 2>/dev/null) && pass "private publish is not scanned" || fail "private publish"
PUB=$($BIN/kunai publish --public --allow-secrets "$SECRET" 2>/dev/null) && pass "--allow-secrets publishes" || fail allow
curl -s "$PUB" | grep -q "$AWS" || fail "allowed pin content"

# New versions of a public pin are scanned too; private ones are not.
CLEAN=$($BIN/kunai publish --public - <<<'nothing secret here')
$BIN/kunai update "$CLEAN" "$SECRET" >/dev/null 2>&1 && fail "update of a public pin with a secret should be refused"
[ "$(curl -s "$CLEAN")" = 'nothing secret here' ] && pass "update refused; latest unchanged" || fail "update leaked"
$BIN/kunai update --allow-secrets "$CLEAN" "$SECRET" >/dev/null 2>&1 && curl -s "$CLEAN" | grep -q "$AWS" && pass "update --allow-secrets publishes" || fail "update allow"
$BIN/kunai update "$PRIV" - <<<'v2 private' >/dev/null && pass "update of a private pin is not scanned" || fail "private update"
# A Kunai private link with its key, pasted into a public pin, is a finding.
$BIN/kunai publish --public - <<<"see $PRIV" >/dev/null 2>&1 && fail "public pin quoting a keyed link should be refused"
pass "a keyed kunai link in a public pin is caught"

# Old key files (bare base64url, before the prefix) still work for updates.
sed 's/^kunai-seed-v1://' "$KUNAI_CONFIG_DIR/seed" > "$KUNAI_CONFIG_DIR/bare" # no sed -i: BSD's differs
cat "$KUNAI_CONFIG_DIR/bare" > "$KUNAI_CONFIG_DIR/seed"; rm "$KUNAI_CONFIG_DIR/bare"
$BIN/kunai update "$PRIV" - <<<'v3 private' >/dev/null && pass "bare base64url key file still owns its pins" || fail "bare seed"
KUNAI_SEED="kunai-seed-v1:$(cat "$KUNAI_CONFIG_DIR/seed")" $BIN/kunai update "$PRIV" - <<<'v4 private' >/dev/null && pass "KUNAI_SEED accepts the prefixed form" || fail "env seed"

# Rotation seen from curl, on every keyed link form the server reads (?k=).
P=${PRIV%%\?*}; K=${PRIV#*\?k=}
ALIAS=$($BIN/kunai alias "$PRIV"); ALIAS=${ALIAS%%\?*}
V1=$($BIN/kunai --json history "$PRIV" | sed -n 's/.*"version": "\(.*\)".*/\1/p' | tail -1)
[ -n "$V1" ] || fail "history json"
for u in "$P?k=$K" "$P/v/1?k=$K" "$KUNAI_INSTANCE/v/$V1?k=$K" "$ALIAS?k=$K"; do
  [ "$(curl -sL -o /dev/null -w '%{http_code}' "$u")" = 200 ] || fail "before revoke: $u"
done
pass "?k= works on latest, numbered, permanent and alias links"
cids() { $BIN/kunai --json history "$1" | grep -E '"(version|content)"'; }
CONTENT_BEFORE=$(cids "$P")
NEW=$($BIN/kunai revoke "$PRIV" 2>/dev/null); NK=${NEW#*\?k=}
for u in "$P?k=$K" "$P/v/1?k=$K" "$KUNAI_INSTANCE/v/$V1?k=$K" "$ALIAS?k=$K"; do
  [ "$(curl -sL -o /dev/null -w '%{http_code}' "$u")" = 403 ] || fail "old key after revoke: $u"
  [ "$(curl -sL -o /dev/null -w '%{http_code}' "${u%%\?*}?k=$NK")" = 200 ] || fail "new key after revoke: ${u%%\?*}"
done
pass "after revoke: old key 403, new key 200, on all four link forms"
CONTENT_AFTER=$(cids "$P")
[ -n "$CONTENT_BEFORE" ] && [ "$CONTENT_BEFORE" = "$CONTENT_AFTER" ] && pass "version and content CIDs unchanged by revoke" || fail "CIDs changed"
echo "milestone 6 CLI end to end: all checks passed"
