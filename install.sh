#!/bin/sh
# Installs the latest detent release for Linux or macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/TYFALY/detent/main/install.sh | sh
#
# Environment:
#   DETENT_INSTALL_DIR   where to put the binary (default ~/.local/bin)
#   DETENT_VERSION       a tag such as v0.2.0 (default: the latest release)
#   DETENT_DOWNLOAD_BASE a mirror holding the release archives
#   DETENT_INSTALL_FFMPEG 1 installs FFmpeg without asking, 0 never asks
#   DETENT_GPU           auto (default): the NVIDIA build on Linux x64 when the
#                        driver and the CUDA 12 runtime are installed; cuda; cpu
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
  Darwin/x86_64) target=x86_64-apple-darwin ;;
  *) die "no prebuilt binary for $os/$arch; build from source (see the README)" ;;
esac

if [ -n "${DETENT_DOWNLOAD_BASE:-}" ]; then
  base="$DETENT_DOWNLOAD_BASE"
elif [ -n "${DETENT_VERSION:-}" ]; then
  base="https://github.com/$REPO/releases/download/$DETENT_VERSION"
else
  base="https://github.com/$REPO/releases/latest/download"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

# Downloads, verifies and unpacks $1.tar.gz into $tmp/$1. Fails quietly when
# the archive is missing; a checksum mismatch stops the install.
fetch() {
  say "downloading $1.tar.gz"
  curl -fsSL --retry 3 -o "$tmp/$1.tar.gz" "$base/$1.tar.gz" || return 1
  curl -fsSL --retry 3 -o "$tmp/$1.tar.gz.sha256" "$base/$1.tar.gz.sha256" || return 1
  expected=$(cut -d ' ' -f 1 < "$tmp/$1.tar.gz.sha256")
  if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp/$1.tar.gz" | cut -d ' ' -f 1)
  else
    actual=$(shasum -a 256 "$tmp/$1.tar.gz" | cut -d ' ' -f 1)
  fi
  [ "$expected" = "$actual" ] || die "checksum mismatch for $1.tar.gz (expected $expected, got $actual)"
  tar -xzf "$tmp/$1.tar.gz" -C "$tmp"
}

# The NVIDIA build transcribes on the GPU but needs the CUDA 12 runtime.
want_cuda=0
case "${DETENT_GPU:-auto}" in
  cuda) want_cuda=1 ;;
  cpu) ;;
  auto)
    if [ "$target" = x86_64-unknown-linux-gnu ] && nvidia-smi -L >/dev/null 2>&1 \
      && ldconfig -p 2>/dev/null | grep -q 'libcublas\.so\.12'; then
      want_cuda=1
    fi ;;
  *) die "DETENT_GPU must be auto, cuda or cpu (got ${DETENT_GPU})" ;;
esac
if [ "$want_cuda" = 1 ] && [ "$target" != x86_64-unknown-linux-gnu ]; then
  say "there is no NVIDIA build for $target; installing the standard one"
  want_cuda=0
fi

name=""
if [ "$want_cuda" = 1 ]; then
  if fetch "detent-$target-cuda" && "$tmp/detent-$target-cuda/detent" --version >/dev/null 2>&1; then
    name="detent-$target-cuda"
    say "using the NVIDIA build: speech recognition runs on the GPU"
  else
    say "the NVIDIA build did not download or does not start here (it needs the CUDA 12 runtime: cudart and cuBLAS); installing the standard one"
  fi
fi
if [ -z "$name" ]; then
  name="detent-$target"
  fetch "$name" || die "download failed: $base/$name.tar.gz"
fi

mkdir -p "$DIR"
cp "$tmp/$name/detent" "$DIR/detent.new"
chmod 755 "$DIR/detent.new"
mv -f "$DIR/detent.new" "$DIR/detent"
# Downloaded binaries are quarantined on macOS, and a release built
# without signing secrets is not notarized.
if [ "$os" = Darwin ]; then
  xattr -d com.apple.quarantine "$DIR/detent" 2>/dev/null || true
fi
say "installed $DIR/detent"

case ":$PATH:" in
  *":$DIR:"*) ;;
  *) say "add it to your PATH:  export PATH=\"$DIR:\$PATH\"" ;;
esac

if ! command -v ffmpeg >/dev/null 2>&1; then
  # The package manager command for FFmpeg on this machine, if we know it.
  sudo=""
  [ "$(id -u)" -ne 0 ] && command -v sudo >/dev/null 2>&1 && sudo="sudo "
  if [ "$os" = Darwin ]; then
    if command -v brew >/dev/null 2>&1; then pm="brew install ffmpeg"; else pm=""; fi
  elif command -v apt-get >/dev/null 2>&1; then pm="${sudo}apt-get install -y ffmpeg"
  elif command -v dnf >/dev/null 2>&1; then pm="${sudo}dnf install -y ffmpeg"
  elif command -v pacman >/dev/null 2>&1; then pm="${sudo}pacman -S --noconfirm ffmpeg"
  elif command -v zypper >/dev/null 2>&1; then pm="${sudo}zypper install -y ffmpeg"
  elif command -v apk >/dev/null 2>&1; then pm="${sudo}apk add ffmpeg"
  else pm=""; fi
  answer="${DETENT_INSTALL_FFMPEG:-}"
  # Piped into sh, stdin is the script: ask on the terminal instead.
  if [ -z "$answer" ] && [ -n "$pm" ] && { : < /dev/tty; } 2>/dev/null; then
    printf 'detent needs FFmpeg. Install it now with "%s"? [y/N] ' "$pm" >&2
    read -r reply < /dev/tty || reply=""
    case "$reply" in [yY]*) answer=1 ;; *) answer=0 ;; esac
  fi
  if [ "$answer" = 1 ] && [ -n "$pm" ]; then
    [ "${pm#*apt-get}" != "$pm" ] && sh -c "${sudo}apt-get update -qq" || true
    sh -c "$pm" || say "FFmpeg install failed; install it yourself: $pm"
  elif [ -n "$pm" ]; then
    say "detent needs FFmpeg:  $pm"
  else
    say "detent needs FFmpeg: install it with your package manager (https://ffmpeg.org/download.html)"
  fi
fi

say ""
say "next:"
say "  detent doctor                          # check this machine"
say "  claude mcp add detent -- $DIR/detent mcp   # use it from Claude Code"
