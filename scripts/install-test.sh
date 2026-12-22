#!/usr/bin/env bash
# The install command the README documents, run as written except for where
# the repository is: one command puts `kunai` and `git-remote-kunai` on the
# path, and git finds the helper. The app shows the same command.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
fail() { echo "FAIL $*"; exit 1; }
CMD=$(grep -m1 -o '^cargo install --git https://github.com/tpae/kunai[^#]*' README.md | sed 's/ *$//') || fail "README.md documents no 'cargo install --git' command"
[ "$(grep -c '^cargo install' README.md)" = 1 ] || fail "README.md documents more than one install command"
grep -qF "\"$CMD\"" crates/kunai-server/src/config.rs || fail "the app's install command is not the README's: $CMD"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
# A clone of the commit checked out here stands in for GitHub.
git clone -q --bare --no-hardlinks "$ROOT" "$T/kunai.git" 2>/dev/null
git -C "$T/kunai.git" fetch -q "$ROOT" HEAD:refs/heads/under-test
git -C "$T/kunai.git" symbolic-ref HEAD refs/heads/under-test
CMD=${CMD/https:\/\/github.com\/tpae\/kunai/file://$T/kunai.git}
echo "$CMD --root <tmp>"
CARGO_TARGET_DIR=$ROOT/target/install-test CARGO_NET_GIT_FETCH_WITH_CLI=true $CMD --root "$T/root" --debug --quiet
export PATH="$T/root/bin:$PATH"
[ "$(command -v kunai)" = "$T/root/bin/kunai" ] || fail "kunai is not on the path"
[ "$(command -v git-remote-kunai)" = "$T/root/bin/git-remote-kunai" ] || fail "git-remote-kunai is not on the path"
kunai --version
# git starts the helper: a server that is not there is the helper's own error.
SAID=$(git ls-remote kunai://127.0.0.1:9/k51qzi5uqu5dgutdk6i1ynyzgkqngpha5xpgia3a5qqp4jsh0u4csozksxel2r 2>&1 || true)
grep -q '^fatal: kunai:' <<<"$SAID" || fail "git does not find git-remote-kunai: $SAID"
echo "ok   one install command gives kunai and git-remote-kunai"
