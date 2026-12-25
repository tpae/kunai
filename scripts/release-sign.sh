#!/usr/bin/env bash
# What the owner of the release key does, on their own machine: no session and
# no CI ever holds the key (docs/releases.md).
#   scripts/release-sign.sh key <file.pub>        put the public key into the source
#   scripts/release-sign.sh app <key>             sign the app's manifest, before the tag
#   scripts/release-sign.sh archives <key> <dir>  sign a release's archives in <dir>
#   scripts/release-sign.sh release <key> <tag>   the same for the draft on GitHub, and publish it
#   scripts/release-sign.sh verify <dir>          check a directory that was signed
# <key> is the private key's file, or the public one's while ssh-agent has the
# private one. ssh-keygen asks for the passphrase itself.
set -euo pipefail
cd "$(dirname "$0")/.."
NAMESPACE=kunai-release
PUB=${KUNAI_RELEASE_PUB:-crates/kunai-cli/src/release.pub}
WORK=$(mktemp -d); trap 'rm -rf "${WORK:?}"' EXIT
sum() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
usage() { sed -n '2,10s/^# \{0,1\}//p' "$0" >&2; exit 2; }
# The key in the source, as ssh-keygen reads who may sign.
signers() {
  local k
  k=$(grep -E '^ssh-ed25519 [A-Za-z0-9+/=]+' "$PUB" | cut -d' ' -f1,2) || { echo "$PUB holds no key yet: $0 key <file.pub>" >&2; exit 1; }
  echo "kunai $k" > "$WORK/signers"
}
good() { ssh-keygen -q -Y verify -f "$WORK/signers" -I kunai -n "$NAMESPACE" -s "$2" < "$1" > /dev/null 2>&1; }
# sign <key> <file> <signature>, checked against the key in the source.
sign() {
  signers
  ssh-keygen -q -Y sign -f "$1" -n "$NAMESPACE" - < "$2" > "$WORK/signature"
  good "$2" "$WORK/signature" || { echo "that is not the key in $PUB: nothing was signed" >&2; exit 1; }
  cp "$WORK/signature" "$3"
}
# The first line names the version, so that an old release cannot be passed off as another.
archives() {
  [ "$(find "$2" -maxdepth 1 -name 'kunai-*.tar.gz' | wc -l)" -gt 0 ] || { echo "$2 has no archives" >&2; exit 1; }
  (cd "$2" && { echo "version $(version)"; sum kunai-*.tar.gz; }) > "$WORK/SHA256SUMS"
  sign "$1" "$WORK/SHA256SUMS" "$2/SHA256SUMS.sig"
  cp "$WORK/SHA256SUMS" "$2/SHA256SUMS"
}
ROOT=$PWD
version() { sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1; }

case "${1:-}" in
  key)
    [ $# = 2 ] || usage
    K=$(grep -E '^ssh-ed25519 [A-Za-z0-9+/=]+' "$2" | cut -d' ' -f1,2) || { echo "$2 is not an Ed25519 public key" >&2; exit 1; }
    sed "s|^RELEASE_KEY=.*|RELEASE_KEY='$K'|" scripts/install.sh > "$WORK/install.sh"
    grep -qF "RELEASE_KEY='$K'" "$WORK/install.sh"
    cat "$WORK/install.sh" > scripts/install.sh
    echo "$K" > "$PUB"
    echo "the release key is now in $PUB and scripts/install.sh; put it into docs/releases.md too, and commit" ;;
  app)
    [ $# = 2 ] || usage
    cargo run --quiet --locked -p kunai-server -- app-manifest > "$WORK/manifest"
    sign "$2" "$WORK/manifest" crates/kunai-server/static/manifest.sig
    echo "signed build $(sum "$WORK/manifest" | cut -c1-16); commit crates/kunai-server/static/manifest.sig, then tag" ;;
  archives) [ $# = 3 ] || usage; archives "$2" "$3"; echo "signed $3/SHA256SUMS" ;;
  release)
    [ $# = 3 ] || usage
    [ "${3#v}" = "$(version)" ] || { echo "$3 is not the version of this checkout, $(version)" >&2; exit 1; }
    mkdir "$WORK/release"
    gh release download "$3" --dir "$WORK/release" --pattern 'kunai-*.tar.gz'
    echo "archives to sign:"; (cd "$WORK/release" && sum kunai-*.tar.gz)
    # The build is reproducible: what CI made can be made here too.
    echo "Build the Linux ones here (scripts/release-build.sh) and compare. Sign and publish? [y/N]"
    read -r YES; [ "$YES" = y ] || { echo "nothing was signed" >&2; exit 1; }
    archives "$2" "$WORK/release"
    gh release upload "$3" "$WORK/release/SHA256SUMS" "$WORK/release/SHA256SUMS.sig" --clobber
    gh release edit "$3" --draft=false ;;
  verify)
    [ $# = 2 ] || usage
    signers
    good "$2/SHA256SUMS" "$2/SHA256SUMS.sig" || { echo "the signature of $2/SHA256SUMS is not by the key in $PUB" >&2; exit 1; }
    (cd "$2" && sed 1d SHA256SUMS | sum -c -) ;;
  *) usage ;;
esac
