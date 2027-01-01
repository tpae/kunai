#!/usr/bin/env bash
# The two install commands the README documents, run as written except for
# where the repository and its releases are: each puts `kunai` and
# `git-remote-kunai` on the path, and git finds the helper. The app shows the
# first one. A download that is wrong or cut short installs nothing.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
fail() { echo "FAIL $*"; exit 1; }
[ "$(grep -cE '^(curl|cargo install) .*tpae/kunai' README.md)" = 2 ] || fail "README.md documents other than two install commands"
CMD=$(grep -o '^curl -fsSL https://raw.githubusercontent.com/tpae/kunai/HEAD/scripts/install.sh | sh$' README.md) || fail "README.md does not document scripts/install.sh"
SRC=$(grep -o '^cargo install --git https://github.com/tpae/kunai[^#]*' README.md | sed 's/ *$//') || fail "README.md documents no 'cargo install --git' command"
grep -qF "\"$CMD\"" crates/kunai-server/src/config.rs || fail "the app's install command is not the README's: $CMD"
grep -qF "$CMD" scripts/install.sh || fail "scripts/install.sh names another command"
T=$(mktemp -d); trap 'rm -rf "${T:?}"' EXIT
OLDPATH=$PATH
works() { # works <directory>: git finds the helper there
  export PATH="$1:$OLDPATH"
  [ "$(command -v kunai)" = "$1/kunai" ] || fail "kunai is not on the path"
  [ "$(command -v git-remote-kunai)" = "$1/git-remote-kunai" ] || fail "git-remote-kunai is not on the path"
  kunai --version
  # git starts the helper: a server that is not there is the helper's own error.
  SAID=$(git ls-remote kunai://127.0.0.1:9/k51qzi5uqu5dgutdk6i1ynyzgkqngpha5xpgia3a5qqp4jsh0u4csozksxel2r 2>&1 || true)
  grep -q '^fatal: kunai:' <<<"$SAID" || fail "git does not find git-remote-kunai: $SAID"
  export PATH=$OLDPATH
}

# From source. A clone of the commit checked out here stands in for GitHub.
git clone -q --bare --no-hardlinks "$ROOT" "$T/kunai.git" 2>/dev/null
git -C "$T/kunai.git" fetch -q "$ROOT" HEAD:refs/heads/under-test
git -C "$T/kunai.git" symbolic-ref HEAD refs/heads/under-test
SRC=${SRC/https:\/\/github.com\/tpae\/kunai/file://$T/kunai.git}
echo "$SRC --root <tmp>"
CARGO_TARGET_DIR=$ROOT/target/install-test CARGO_NET_GIT_FETCH_WITH_CLI=true $SRC --root "$T/root" --debug --quiet
works "$T/root/bin"
echo "ok   built from source: kunai and git-remote-kunai"

# A release, as scripts/release-build.sh lays it out, of the programs just built.
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) A=x86_64-unknown-linux-musl ;; Linux-aarch64) A=aarch64-unknown-linux-musl ;;
  Darwin-arm64) A=aarch64-apple-darwin ;; Darwin-x86_64) A=x86_64-apple-darwin ;;
esac
REL=$T/releases/latest/download F=kunai-$A.tar.gz
mkdir -p "$REL"
tar -czf "$REL/$F" -C "$T/root/bin" kunai git-remote-kunai
export KUNAI_RELEASES=file://$T/releases
RUN=${CMD/https:\/\/raw.githubusercontent.com\/tpae\/kunai\/HEAD/file://$T}
[ "$RUN" != "$CMD" ] || fail "the command names another address"
run() { HOME=$T/$1 sh -c "$RUN" 2>&1; }

mkdir -p "$T/scripts"; cp scripts/install.sh "$T/scripts/"
if SAID=$(run nosums); then fail "it installs without checksums"; fi
grep -q 'has no checksums' <<<"$SAID" || fail "$SAID"
scripts/release-sums.sh "$REL"
V=$(sed -n '1s/^version //p' "$REL/SHA256SUMS")
echo "$CMD"
SAID=$(run home) || fail "$SAID"
grep -q "installed kunai .* in $T/home/.local/bin" <<<"$SAID" && grep -q 'is not on your PATH' <<<"$SAID" || fail "$SAID"
works "$T/home/.local/bin"
SAID=$(run home) || fail "a second time: $SAID"
[ "$(ls -A "$T/home/.local/bin" | wc -l)" = 2 ] || fail "files are left over: $(ls -A "$T/home/.local/bin")"
echo "ok   the installer gives kunai and git-remote-kunai, and again over themselves"

nothing() { # nothing <home> <what it must say>
  if SAID=$(run "$1"); then fail "it passed: $SAID"; fi
  grep -q "$2" <<<"$SAID" || fail "it does not say \"$2\": $SAID"
  [ ! -e "$T/$1/.local/bin/kunai" ] || fail "it installed something: $SAID"
}
cp -r "$REL" "$T/good"; again() { cp "$T/good/"* "$REL/"; }
echo x >> "$REL/$F"; nothing changed "does not match its checksum"
again; sed -i.old "s/  $F\$/  other.tar.gz/" "$REL/SHA256SUMS"; nothing unnamed "does not match its checksum"
again; : > "$REL/SHA256SUMS"; nothing empty "does not match its checksum"
again; mv "$REL/SHA256SUMS" "$T/aside"; nothing nosums "has no checksums"
# A release by its tag, and an older one in the place of the one asked for.
again; mkdir -p "$T/releases/download"; cp -r "$T/good" "$T/releases/download/v9.9.9"; cp -r "$T/good" "$T/releases/download/v$V"
KUNAI_VERSION=v9.9.9 nothing old "asked for v9.9.9 and got v"
SAID=$(KUNAI_VERSION=v$V run tagged) || fail "by its tag: $SAID"
again; mv "$REL/$F" "$T/aside"; nothing none "cargo install --git"
mkdir "$T/fake"; printf '#!/bin/sh\n[ "$1" = -s ] && echo Linux || echo riscv64\n' > "$T/fake/uname"; chmod +x "$T/fake/uname"
PATH=$T/fake:$PATH nothing riscv "no build for riscv64"
# Cut short anywhere, the script does nothing.
SIZE=$(wc -c < "$T/scripts/install.sh")
for n in $(seq 200 150 $((SIZE - 6))) $((SIZE - 6)); do
  head -c "$n" "$T/scripts/install.sh" | HOME=$T/cut PATH=$T/fake:$PATH sh > "$T/said" 2>&1 || true
  if grep -q '^kunai:' "$T/said" || [ -e "$T/cut" ]; then fail "$n bytes of the installer do something: $(cat "$T/said")"; fi
done
echo "ok   a changed, missing or cut-short download installs nothing"
