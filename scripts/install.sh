#!/bin/sh
# Install `kunai` and `git-remote-kunai` (git needs it for kunai:// links):
#   curl -fsSL https://raw.githubusercontent.com/tpae/kunai/HEAD/scripts/install.sh | sh
# It fetches the archive for this machine from the newest release, checks its
# SHA-256 against the one published next to it, and puts two files into
# ~/.local/bin. It asks for no root and changes nothing else.
#   KUNAI_INSTALL_DIR  another directory
#   KUNAI_VERSION      a release's tag, such as v0.2.0
# The checksum finds a broken download. It does not protect against whoever
# can write to the repository's releases: archive and checksum come from there.
set -eu

say() { echo "kunai: $*" >&2; }
fail() { say "$*"; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || fail "this needs $1, which is not on your PATH"; }

# All of it is read before any of it runs, so a download cut short does nothing.
main() {
  need curl; need tar; need uname; need mktemp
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
  curl -fsSL --retry 3 -o "$tmp/$file.sha256" "$url/$file.sha256" || fail "could not fetch the checksum of $file; nothing was installed"
  want=$(cut -d' ' -f1 "$tmp/$file.sha256")
  if command -v sha256sum >/dev/null 2>&1; then have=$(sha256sum "$tmp/$file"); else need shasum; have=$(shasum -a 256 "$tmp/$file"); fi
  have=${have%% *}
  [ ${#want} -eq 64 ] && [ "$want" = "$have" ] || fail "$file does not match its checksum; nothing was installed"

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
