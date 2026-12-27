#!/usr/bin/env bash
# Share links and secrets with the real binaries (milestone 6, rewritten in
# session 6): a publish warns about secrets and goes on, a share link that
# reaches one is refused, every address below a link, what a link that was
# turned off answers, that no token reaches the server's log or files, and
# the formats of the key file.
# The browser side is tests/browser/m6-links.cjs.
# KUNAI_KUBO_CONTAINER, KUNAI_KUBO_RPC_PORT and KUNAI_KUBO_GW_PORT move Kubo.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/target/debug
WORK=$(mktemp -d)
PORT=${KUNAI_E2E_PORT:-8092}
export KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_PUBLIC_URL=http://127.0.0.1:$PORT
# The most the server can be made to log.
export KUNAI_KUBO_API=http://127.0.0.1:${KUNAI_KUBO_RPC_PORT:-5001} KUNAI_KUBO_OFFLINE=true RUST_LOG=trace
export KUNAI_CONFIG_DIR=$WORK/cli KUNAI_INSTANCE=http://127.0.0.1:$PORT
# Many dead links are asked for from one address here.
export KUNAI_RATE_LINK_MISS_BURST=1000 KUNAI_RATE_IP_BURST=1000
unset KUNAI_SEED
scripts/kubo-offline.sh start
SERVER=
cleanup() { [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null; scripts/kubo-offline.sh stop; rm -rf "$WORK"; }
trap cleanup EXIT
$BIN/kunai-server serve > "$WORK/server.log" 2>&1 & SERVER=$!
for _ in $(seq 50); do curl -sf "$KUNAI_INSTANCE/healthz" >/dev/null && break; sleep 0.2; done
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; exit 1; }
status() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
reader() { KUNAI_CONFIG_DIR=$WORK/reader $BIN/kunai "$@"; }
# Every token this script makes, for the search at the end.
TOKENS=()
share() { LINK=$($BIN/kunai share "$@" 2>"$WORK/err") || return 1; TOKENS+=("${LINK##*/s/}"); }

# Fake credentials, built at run time so this file itself scans clean.
AWS="AKIA$(printf 'Q%.0s' $(seq 16))"
ANT="sk-ant-api03-$(printf 'Z%.0s' $(seq 60))"
SECRET=$WORK/secret.env; printf 'export AWS_ACCESS_KEY_ID=%s\nANTHROPIC_API_KEY=%s\n' "$AWS" "$ANT" > "$SECRET"

# --- Key file: new files carry the prefix; a bare base64url file still loads ----------------
$BIN/kunai key init >/dev/null 2>&1
grep -q '^kunai-seed-v1:' "$KUNAI_CONFIG_DIR/seed" && pass "new key file is kunai-seed-v1:<b64url>" || fail "key file format"
[ "$(stat -c %a "$KUNAI_CONFIG_DIR/seed" 2>/dev/null || stat -f %Lp "$KUNAI_CONFIG_DIR/seed")" = 600 ] && pass "only its owner can read it" || fail "key file mode"
[ "$($BIN/kunai key export)" = "$(cat "$KUNAI_CONFIG_DIR/seed")" ] && pass "key export prints the same text" || fail export

# --- Secrets: a publish warns and goes on; a share link that reaches one is refused ----------
PIN=$($BIN/kunai publish "$SECRET" 2>"$WORK/err") || fail "publish with a secret: $(cat "$WORK/err")"
OUT=$(cat "$WORK/err")
echo "$OUT" | grep -q 'line:1 looks like a AWS access key ID' && echo "$OUT" | grep -q 'line:2 looks like a Anthropic API key' \
  && pass "publish goes on and names each line" || fail "warning text: $OUT"
[ "$($BIN/kunai get "$PIN")" = "$(cat "$SECRET")" ] || fail "the pin's text"
share "$PIN" && fail "a link that shows a secret should be refused"
OUT=$OUT$(cat "$WORK/err")
grep -q 'line:1 looked like a AWS access key ID in version 1' "$WORK/err" && grep -q -- '--allow-secrets' "$WORK/err" && pass "share refuses it, names the lines and --allow-secrets" || fail "refusal: $(cat "$WORK/err")"
echo "$OUT" | grep -qe "$AWS" -e "$ANT" && fail "a warning echoes the secret"
pass "no warning echoes the secret"
[ -z "$($BIN/kunai links "$PIN" 2>/dev/null)" ] && pass "a refused link was not made" || fail "links after a refusal"
# An older version is still within reach of a link that follows the pin.
$BIN/kunai update "$PIN" - <<<'nothing secret here' >/dev/null
share "$PIN" && fail "version 1 of the pin still holds the secret"
pass "a clean new version does not lift the refusal"
share "$PIN" --allow-secrets && [ "$(curl -s "$LINK")" = 'nothing secret here' ] && [ "$(curl -s "$LINK/v/1" | sed -n 2p)" = "ANTHROPIC_API_KEY=$ANT" ] \
  && pass "--allow-secrets makes the link" || fail "allowed link: $(cat "$WORK/err")"
SEEN=$LINK
# A link to one version from before the secret came in needs no asking.
LATE=$($BIN/kunai publish - <<<'clean at first' 2>/dev/null)
$BIN/kunai update "$LATE" "$SECRET" >/dev/null 2>"$WORK/err" && grep -q 'looks like a' "$WORK/err" || fail "update with a secret: $(cat "$WORK/err")"
share "$LATE" && fail "version 2 holds the secret"
share "$LATE" --version 1 && [ "$(curl -s "$LINK")" = 'clean at first' ] && [ "$(status "$LINK/v/2")" = 404 ] && pass "a link to a version from before the secret is made, and stays there" || fail "link to version 1: $(cat "$WORK/err")"
# publish --share: the pin is there, the link is not.
if OUT=$($BIN/kunai publish --share 7d "$SECRET" 2>&1); then fail "publish --share with a secret should make no link"; fi
echo "$OUT" | grep -q "published $KUNAI_INSTANCE/p/k51" && pass "publish --share publishes, makes no link and says so" || fail "publish --share: $OUT"
# A kunai seed is a credential too.
$BIN/kunai publish "$KUNAI_CONFIG_DIR/seed" >/dev/null 2>"$WORK/err" && grep -q 'line:1 looks like a Kunai key' "$WORK/err" && pass "a kunai key in a pin is caught" || fail "a pin that holds a key: $(cat "$WORK/err")"

# So is a share link.
$BIN/kunai publish - <<<"see $SEEN for it" >/dev/null 2>"$WORK/err" && grep -q 'line:1 looks like a Kunai share link' "$WORK/err" && pass "a share link in a pin is caught" || fail "a pin that quotes a share link: $(cat "$WORK/err")"

# --- A folder: findings and links per path, every address below a link ------------------------
mkdir -p "$WORK/dir/docs" "$WORK/dir/conf"
echo '# Read me' > "$WORK/dir/docs/a.md"; printf 'x\nkey = %s\n' "$AWS" > "$WORK/dir/conf/keys.txt"
REPO=$($BIN/kunai publish "$WORK/dir" 2>/dev/null)
share "$REPO" conf && fail "a link to conf reaches the secret"
grep -q 'conf/keys.txt:2 ' "$WORK/err" || fail "the refusal does not name the file: $(cat "$WORK/err")"
share "$REPO" docs || fail "share docs: $(cat "$WORK/err")"
pass "a link to a folder is refused only when that folder has the finding"
DOCS=$LINK
[ "$(curl -s "$DOCS")" = "$(printf 'file\t10\ta.md')" ] && [ "$(curl -s "$DOCS/raw/a.md")" = '# Read me' ] && curl -s "$DOCS/ls" | grep -q '"name":"a.md"' \
  && [ "$(curl -s "$DOCS/bundle" | python3 -Ic 'import sys, tarfile
for m in (t := tarfile.open(fileobj=sys.stdin.buffer, mode="r|*")):
    if m.name.endswith("/a.md"): sys.stdout.buffer.write(t.extractfile(m).read())')" = '# Read me' ] && pass "a folder's link: index, raw, ls and bundle" || fail "below $DOCS"
for p in raw/conf/keys.txt files/conf/keys.txt ls/conf raw/../conf/keys.txt raw/docs/a.md; do
  [ "$(status --path-as-is "$DOCS/$p")" != 200 ] || fail "the link to docs answers $p"
done
curl -s "$DOCS/ls" "$DOCS" "$DOCS/bundle" | grep -aqe conf -e keys.txt && fail "the link to docs names what is beside it"
pass "it reaches and names nothing beside the folder"

# --- Turned off: the answer is the one for a link that never existed --------------------------
share "$LATE" --version 1 --label 'for the test' || fail "share: $(cat "$WORK/err")"
[ "$(reader get "$LINK")" = 'clean at first' ] || fail "the link before it is turned off"
NEVER=$KUNAI_INSTANCE/s/$(head -c 32 /dev/urandom | base64 | tr '+/' '-_' | tr -d '=\n')
answer() { curl -s -i "$@" | tr -d '\r' | grep -vi '^date:'; }
LIST=$($BIN/kunai links "$LATE"); grep -q 'for the test' <<< "$LIST" || fail "links does not list it"
$BIN/kunai unshare "$LATE" "$LINK" >/dev/null || fail unshare
for p in "" /v/1 /raw /raw/x /files/x /ls /bundle; do
  for accept in '*/*' text/html; do
    A=$(answer -H "Accept: $accept" "$LINK$p"); B=$(answer -H "Accept: $accept" "$NEVER$p")
    [ "$A" = "$B" ] && echo "$A" | head -1 | grep -q ' 404' || fail "$p for $accept: $(diff <(echo "$A") <(echo "$B") | head -5; echo "$A" | head -1)"
  done
done
curl -s "$LINK" | grep -q 'this link does not work: it may have expired or been turned off' || fail "the dead link's text"
A=$(reader get "$LINK" 2>&1 || true); B=$(reader get "$NEVER" 2>&1 || true)
[ "$A" = "$B" ] && [ -n "$A" ] || fail "kunai get tells them apart: $A / $B"
pass "unshare: status, headers and body are those of a link that never existed, on every address"
LIST=$($BIN/kunai links "$LATE"); grep -q 'for the test' <<< "$LIST" && fail "links still lists it"
[ "$(curl -s "$DOCS/raw/a.md")" = '# Read me' ] && [ "$(status "$SEEN")" = 200 ] && pass "other links go on working" || fail "another link"
$BIN/kunai unshare "$REPO" "$(basename -- "$($BIN/kunai links "$REPO" | cut -f1)")" >/dev/null && [ "$(status "$DOCS")" = 404 ] && pass "unshare takes the ID from kunai links" || fail "unshare by ID"

# --- Old key files (bare base64url, before the prefix) still work ------------------------------
sed 's/^kunai-seed-v1://' "$KUNAI_CONFIG_DIR/seed" > "$KUNAI_CONFIG_DIR/bare" # no sed -i: BSD's differs
cat "$KUNAI_CONFIG_DIR/bare" > "$KUNAI_CONFIG_DIR/seed"; rm "$KUNAI_CONFIG_DIR/bare"
$BIN/kunai update "$PIN" - <<<'v3' >/dev/null && pass "bare base64url key file still owns its pins" || fail "bare seed"
KUNAI_SEED="kunai-seed-v1:$(cat "$KUNAI_CONFIG_DIR/seed")" KUNAI_CONFIG_DIR=$WORK/none $BIN/kunai update "$PIN" - <<<'v4' >/dev/null && [ "$($BIN/kunai get "$PIN")" = v4 ] && pass "KUNAI_SEED accepts the prefixed form" || fail "env seed"

# --- No token in the server's log or files -----------------------------------------------------
# Requests with a token in the wrong place, too.
status "$KUNAI_INSTANCE/p/${TOKENS[0]}" "$KUNAI_INSTANCE/${TOKENS[0]}" "$KUNAI_INSTANCE/?t=${TOKENS[0]}" >/dev/null
search() { # exits 1 and names what it found; the tokens, then the seed, come on stdin
  python3 -I -c '
import base64, os, sys
names = sys.stdin.read().split()
found, files, size = [], 0, 0
for root in sys.argv[1:]:
    for f in ([root] if os.path.isfile(root) else [os.path.join(d, x) for d, _, fs in os.walk(root) for x in fs]):
        b = open(f, "rb").read()
        files += 1
        size += len(b)
        for i, t in enumerate(names):
            raw = base64.urlsafe_b64decode(t + "=")
            for what, x in (("text", t.encode()), ("raw", raw), ("hex", raw.hex().encode()), ("base64", base64.b64encode(raw).rstrip(b"="))):
                if x in b:
                    found.append(f"secret {i} as {what} in {f}")
print("\n".join(found) if found else f"{len(names)} secrets, {files} files, {size} bytes")
sys.exit(bool(found))' "$@"
}
SECRETS=$(printf '%s\n' "${TOKENS[@]}"; cat "$KUNAI_CONFIG_DIR/seed")
[ "${#TOKENS[@]}" -ge 4 ] || fail "only ${#TOKENS[@]} tokens to look for"
grep -q 'GET /s/{' "$WORK/server.log" || fail "the log has no line for a share link's route"
N=$(search "$WORK/server.log" "$KUNAI_DATA" <<<"$SECRETS") && pass "no token and no seed in the server's log or data directory ($N)" || fail "$N"
# The search itself finds one that is there.
echo "x${TOKENS[0]}x" > "$WORK/planted"; search "$WORK/planted" <<<"$SECRETS" >/dev/null && fail "the search misses a planted token"
echo "milestone 6 share links end to end: all checks passed"
