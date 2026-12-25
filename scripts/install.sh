#!/bin/sh
# Install `kunai` and `git-remote-kunai` (git needs it for kunai:// links):
#   curl -fsSL https://raw.githubusercontent.com/tpae/kunai/HEAD/scripts/install.sh | sh
# It fetches the archive for this machine from the newest release, checks the
# release's signature and the archive's SHA-256, and puts two files into
# ~/.local/bin. It asks for no root and changes nothing else.
#   KUNAI_INSTALL_DIR  another directory
#   KUNAI_VERSION      a release's tag, such as v0.2.0
# The signature is by a key that is not on GitHub and that CI does not have: who
# can write to the repository's releases cannot make one. This script itself
# comes from the repository, and so does the key below. Whoever can change
# those can change both; compare the key with docs/releases.md in a copy
# that you had before (D294).
set -eu

# Put here by scripts/release-sign.sh key.
RELEASE_KEY='THE-RELEASE-KEY-GOES-HERE'

say() { echo "kunai: $*" >&2; }
fail() { say "$*"; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || fail "this needs $1, which is not on your PATH"; }

# All of it is read before any of it runs, so a download cut short does nothing.
main() {
  need curl; need tar; need uname; need mktemp; need sed
  case "$RELEASE_KEY" in
    "ssh-ed25519 "*) ;;
    *) fail "there is no signed release yet. Build it: cargo install --git https://github.com/tpae/kunai kunai-cli --locked" ;;
  esac
  command -v ssh-keygen >/dev/null 2>&1 || fail "this needs ssh-keygen (OpenSSH 8.2 or newer) to check the release's signature"
  from=${KUNAI_RELEASES:-https://github.com/tpae/kunai/releases}
  dir=${KUNAI_INSTALL_DIR:-$HOME/.local/bin}
  case "$(uname -s)" in
    Linux) os=unknown-linux-musl ;;
    Darwin) os=apple-darwin ;;
    *) fail "there is no build for $(uname -s). Build it: cargo install --git https://github.com/tpae/kunai kunai-cli --locked" ;;
  esac
  case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) fail "there is no build for $(uname -m). Build it: cargo install --git https://github.com/tpae/kunai kunai-cli --locked" ;;
  esac
  # A shell that Rosetta translates says x86_64 on an Apple chip.
  if [ "$os" = apple-darwin ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then arch=aarch64; fi
  file=kunai-$arch-$os.tar.gz
  if [ -n "${KUNAI_VERSION:-}" ]; then url=$from/download/$KUNAI_VERSION; else url=$from/latest/download; fi

  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  trap 'exit 1' INT TERM
  curl -fsSL --retry 3 -o "$tmp/$file" "$url/$file" ||
    fail "could not fetch $url/$file. If there is no release yet, build it: cargo install --git https://github.com/tpae/kunai kunai-cli --locked"
  for f in SHA256SUMS SHA256SUMS.sig; do
    curl -fsSL --retry 3 -o "$tmp/$f" "$url/$f" || fail "this release is not signed ($f could not be fetched); nothing was installed"
  done
  echo "kunai $RELEASE_KEY" > "$tmp/signers"
  ssh-keygen -Y verify -f "$tmp/signers" -I kunai -n kunai-release -s "$tmp/SHA256SUMS.sig" < "$tmp/SHA256SUMS" >/dev/null 2>&1 ||
    fail "the signature of this release is not by the release key; nothing was installed"
  signed=$(sed -n '1s/^version //p' "$tmp/SHA256SUMS")
  if [ -n "${KUNAI_VERSION:-}" ] && [ "v$signed" != "$KUNAI_VERSION" ]; then
    fail "asked for $KUNAI_VERSION and got v$signed; nothing was installed"
  fi
  want=$(sed -n "s/^\([0-9a-f]\{64\}\)  $file\$/\1/p" "$tmp/SHA256SUMS")
  if command -v sha256sum >/dev/null 2>&1; then have=$(sha256sum "$tmp/$file"); else need shasum; have=$(shasum -a 256 "$tmp/$file"); fi
  have=${have%% *}
  [ ${#want} -eq 64 ] && [ "$want" = "$have" ] || fail "$file does not match its signed checksum; nothing was installed"

  tar -xzf "$tmp/$file" -C "$tmp" kunai git-remote-kunai
  version=$("$tmp/kunai" --version) || fail "the build does not run on this machine; nothing was installed"
  mkdir -p "$dir"
  # Renamed into place: a running kunai keeps its file, and none is half there.
  for b in kunai git-remote-kunai; do
    cp "$tmp/$b" "$dir/.$b.new"
    chmod 755 "$dir/.$b.new"
    mv -f "$dir/.$b.new" "$dir/$b"
  done
  say "installed $version and git-remote-kunai in $dir"
  case ":$PATH:" in
    *":$dir:"*) ;;
    *) say "$dir is not on your PATH. Add this to your shell's profile: export PATH=\"$dir:\$PATH\"" ;;
  esac
}
main
