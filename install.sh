#!/bin/sh
# Installs the latest detent release for Linux or macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/TYFALY/detent/main/install.sh | sh
#
# Environment:
#   DETENT_INSTALL_DIR   where to put the binary (default ~/.local/bin)
#   DETENT_VERSION       a tag such as v0.2.0 (default: the latest release)
#   DETENT_DOWNLOAD_BASE a mirror holding the release archives
set -eu

REPO="TYFALY/detent"
DIR="${DETENT_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf '%s\n' "$*" >&2; }
die() { say "error: $*"; exit 1; }

command -v curl >/dev/null 2>&1 || die "curl is required"
command -v tar >/dev/null 2>&1 || die "tar is required"

os=$(uname -s)
arch=$(uname -m)
case "$os/$arch" in
  Linux/x86_64 | Linux/amd64) target=x86_64-unknown-linux-gnu ;;
  Linux/aarch64 | Linux/arm64) target=aarch64-unknown-linux-gnu ;;
  Darwin/arm64) target=aarch64-apple-darwin ;;
  Darwin/x86_64)
    die "no prebuilt binary for Intel Macs; build from source: cargo install --git https://github.com/$REPO detent-cli --features whisper" ;;
  *) die "no prebuilt binary for $os/$arch; build from source (see the README)" ;;
esac

if [ -n "${DETENT_DOWNLOAD_BASE:-}" ]; then
  base="$DETENT_DOWNLOAD_BASE"
elif [ -n "${DETENT_VERSION:-}" ]; then
  base="https://github.com/$REPO/releases/download/$DETENT_VERSION"
else
  base="https://github.com/$REPO/releases/latest/download"
fi
name="detent-$target"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "downloading $name.tar.gz"
curl -fsSL --retry 3 -o "$tmp/$name.tar.gz" "$base/$name.tar.gz" \
  || die "download failed: $base/$name.tar.gz"
curl -fsSL --retry 3 -o "$tmp/$name.tar.gz.sha256" "$base/$name.tar.gz.sha256" \
  || die "checksum download failed"

expected=$(cut -d ' ' -f 1 < "$tmp/$name.tar.gz.sha256")
if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum "$tmp/$name.tar.gz" | cut -d ' ' -f 1)
else
  actual=$(shasum -a 256 "$tmp/$name.tar.gz" | cut -d ' ' -f 1)
fi
[ "$expected" = "$actual" ] || die "checksum mismatch (expected $expected, got $actual)"

tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
mkdir -p "$DIR"
cp "$tmp/$name/detent" "$DIR/detent.new"
chmod 755 "$DIR/detent.new"
mv -f "$DIR/detent.new" "$DIR/detent"
# Downloaded binaries are quarantined on macOS; this one is not notarized.
if [ "$os" = Darwin ]; then
  xattr -d com.apple.quarantine "$DIR/detent" 2>/dev/null || true
fi
say "installed $DIR/detent"

case ":$PATH:" in
  *":$DIR:"*) ;;
  *) say "add it to your PATH:  export PATH=\"$DIR:\$PATH\"" ;;
esac

if ! command -v ffmpeg >/dev/null 2>&1; then
  if [ "$os" = Darwin ]; then
    say "detent needs FFmpeg:  brew install ffmpeg"
  else
    say "detent needs FFmpeg:  sudo apt install ffmpeg   (or your distro's package)"
  fi
fi

say ""
say "next:"
say "  detent doctor                          # check this machine"
say "  claude mcp add detent -- $DIR/detent mcp   # use it from Claude Code"
