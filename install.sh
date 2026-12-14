#!/usr/bin/env sh
# packctx installer - https://github.com/johuniq/packctx
#
#   curl -fsSL https://raw.githubusercontent.com/johuniq/packctx/main/install.sh | sh
#
# Environment variables:
#   PACKCTX_VERSION        tag to install, e.g. v0.1.0 (default: latest release)
#   PACKCTX_INSTALL_DIR    install directory (default: $HOME/.local/bin)
#   PACKCTX_SKIP_CHECKSUM  set to 1 to skip SHA-256 verification (not recommended)
#   PACKCTX_BASE_URL       download base URL for mirrors/testing (requires PACKCTX_VERSION)
set -eu

REPO="johuniq/packctx"
BIN="packctx"
INSTALL_DIR="${PACKCTX_INSTALL_DIR:-$HOME/.local/bin}"

if [ -t 2 ]; then
    GREEN='\033[0;32m'; YELLOW='\033[1;33m'; RED='\033[0;31m'; NC='\033[0m'
else
    GREEN=''; YELLOW=''; RED=''; NC=''
fi
info() { printf "%b[INFO]%b %s\n" "$GREEN" "$NC" "$1" >&2; }
warn() { printf "%b[WARN]%b %s\n" "$YELLOW" "$NC" "$1" >&2; }
die() { printf "%b[ERROR]%b %s\n" "$RED" "$NC" "$1" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

download() {
    if have curl; then
        curl -fsSL "$1" -o "$2"
    elif have wget; then
        wget -qO "$2" "$1"
    else
        die "need curl or wget"
    fi
}

case "$(uname -s)" in
    Linux*) OS="linux" ;;
    Darwin*) OS="darwin" ;;
    CYGWIN* | MINGW* | MSYS*) OS="windows" ;;
    *) die "unsupported operating system: $(uname -s)" ;;
esac
case "$(uname -m)" in
    x86_64 | amd64) ARCH="x86_64" ;;
    arm64 | aarch64) ARCH="aarch64" ;;
    *) die "unsupported architecture: $(uname -m)" ;;
esac

FALLBACK_TARGET=""
case "$OS" in
    linux)
        TARGET="$ARCH-unknown-linux-musl" # static: runs on glibc and musl distros alike
        FALLBACK_TARGET="$ARCH-unknown-linux-gnu"
        ;;
    darwin) TARGET="$ARCH-apple-darwin" ;;
    windows)
        [ "$ARCH" = "x86_64" ] || die "unsupported architecture for Windows: $ARCH"
        TARGET="x86_64-pc-windows-msvc"
        ;;
esac
if [ "$OS" = "windows" ]; then
    EXT="zip"
    BIN_FILE="$BIN.exe"
else
    EXT="tar.gz"
    BIN_FILE="$BIN"
fi

# Latest tag: follow the /releases/latest redirect (no API rate limit), API as fallback.
VERSION="${PACKCTX_VERSION:-}"
if [ -z "$VERSION" ]; then
    [ -z "${PACKCTX_BASE_URL:-}" ] || die "PACKCTX_BASE_URL requires PACKCTX_VERSION"
    have curl || die "need curl to look up the latest release (or set PACKCTX_VERSION=vX.Y.Z)"
    VERSION=$(curl -sI "https://github.com/$REPO/releases/latest" |
        grep -i '^location:' | sed -E 's|.*/tag/([^[:space:]]+).*|\1|' | tr -d '\r')
    if [ -z "$VERSION" ]; then
        warn "redirect lookup failed, falling back to the GitHub API"
        VERSION=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" |
            grep '"tag_name":' | sed -E 's/.*"([^"]+)".*/\1/')
    fi
    [ -n "$VERSION" ] || die "could not determine the latest version (set PACKCTX_VERSION=vX.Y.Z to pin)"
fi
case "$VERSION" in v*) ;; *) VERSION="v$VERSION" ;; esac

BASE="${PACKCTX_BASE_URL:-https://github.com/$REPO/releases/download/$VERSION}"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM

info "Detected: $OS $ARCH"
info "Version: $VERSION"

SKIP="${PACKCTX_SKIP_CHECKSUM:-0}"
if [ "$SKIP" = "1" ]; then
    warn "PACKCTX_SKIP_CHECKSUM=1 set: skipping checksum verification (NOT RECOMMENDED)"
else
    download "$BASE/checksums.txt" "$TMP/checksums.txt" ||
        die "could not download checksums.txt; refusing to install an unverified binary (PACKCTX_SKIP_CHECKSUM=1 overrides)"
    if [ -n "$FALLBACK_TARGET" ] && ! grep -q "[[:space:]]$BIN-$TARGET\.$EXT\$" "$TMP/checksums.txt"; then
        warn "$VERSION has no $BIN-$TARGET.$EXT, falling back to $FALLBACK_TARGET"
        TARGET="$FALLBACK_TARGET"
    fi
fi

ASSET="$BIN-$TARGET.$EXT"
info "Target: $TARGET"
info "Downloading $BASE/$ASSET"
download "$BASE/$ASSET" "$TMP/$ASSET" || die "download failed: $BASE/$ASSET"

if [ "$SKIP" != "1" ]; then
    info "Verifying SHA-256 checksum..."
    EXPECTED=$(grep "[[:space:]]$ASSET\$" "$TMP/checksums.txt" | awk '{print $1}')
    [ -n "$EXPECTED" ] || die "no checksum for $ASSET in checksums.txt; refusing to install"
    if have sha256sum; then
        ACTUAL=$(sha256sum "$TMP/$ASSET" | awk '{print $1}')
    elif have shasum; then
        ACTUAL=$(shasum -a 256 "$TMP/$ASSET" | awk '{print $1}')
    else
        die "need sha256sum or shasum to verify the download (PACKCTX_SKIP_CHECKSUM=1 overrides)"
    fi
    [ "$EXPECTED" = "$ACTUAL" ] || die "checksum mismatch for $ASSET (expected $EXPECTED, got $ACTUAL)"
fi

if [ "$EXT" = "zip" ]; then
    if have unzip; then unzip -q -o "$TMP/$ASSET" -d "$TMP/x"; else mkdir -p "$TMP/x" && tar -xf "$TMP/$ASSET" -C "$TMP/x"; fi
else
    mkdir -p "$TMP/x" && tar -xzf "$TMP/$ASSET" -C "$TMP/x"
fi
[ -f "$TMP/x/$BIN_FILE" ] || die "archive did not contain $BIN_FILE"

mkdir -p "$INSTALL_DIR"
if have install; then
    install -m 755 "$TMP/x/$BIN_FILE" "$INSTALL_DIR/$BIN_FILE"
else
    cp "$TMP/x/$BIN_FILE" "$INSTALL_DIR/$BIN_FILE" && chmod 755 "$INSTALL_DIR/$BIN_FILE"
fi

info "Installed: $INSTALL_DIR/$BIN_FILE"
case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *) warn "$INSTALL_DIR is not on your PATH. Add it with:  export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac
"$INSTALL_DIR/$BIN_FILE" --version >&2 || true
