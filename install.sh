#!/usr/bin/env sh
# Universal installer for iosforge on Linux and Windows (WSL 2).
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/dekay7/iosforge/main/install.sh | sh
#   ./install.sh                    # build and install from a local checkout
#   ./install.sh --from-source      # force building from source
#   ./install.sh --version v0.3.0   # install a specific release
set -eu

REPO="${IOSFORGE_REPO:-dekay7/iosforge}"
REPO_URL="${IOSFORGE_REPO_URL:-https://github.com/${REPO}.git}"
BIN_DIR="${IOSFORGE_BIN_DIR:-$HOME/.local/bin}"
VERSION="${IOSFORGE_VERSION:-latest}"
FROM_SOURCE=0

usage() {
  cat <<'EOF'
Install iosforge (self-hosted iOS build, simulator, test, and deploy tool).

Usage:
  curl -fsSL https://raw.githubusercontent.com/dekay7/iosforge/main/install.sh | sh
  install.sh [--from-source] [--version <tag>] [--bin-dir <dir>]

Options:
  --from-source      Build from source with Cargo instead of downloading a release binary
  --version <tag>    Install a specific release tag (for example v0.3.0)
  --bin-dir <dir>    Installation directory (default: ~/.local/bin)
  -h, --help         Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --from-source)
      FROM_SOURCE=1
      shift
      ;;
    --version)
      [ "$#" -ge 2 ] || { echo "error: --version requires an argument" >&2; exit 2; }
      VERSION="$2"
      shift 2
      ;;
    --bin-dir)
      [ "$#" -ge 2 ] || { echo "error: --bin-dir requires an argument" >&2; exit 2; }
      BIN_DIR="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

say() {
  printf '==> %s\n' "$1"
}

err() {
  printf 'error: %s\n' "$1" >&2
}

need_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    err "required command not found: $1"
    return 1
  fi
}

verify_sha256() {
  file="$1"
  sums="$2"
  expected="$(awk -v f="$(basename "$file")" '$2 == f || $2 == "*" f { print $1; exit }' "$sums")"
  if [ -z "$expected" ]; then
    err "checksum entry for $(basename "$file") not found in SHA256SUMS"
    return 1
  fi

  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$file" | awk '{ print $1 }')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$file" | awk '{ print $1 }')"
  elif command -v openssl >/dev/null 2>&1; then
    actual="$(openssl dgst -sha256 "$file" | awk '{ print $NF }')"
  else
    err "no SHA-256 tool found (need sha256sum, shasum, or openssl) to verify download"
    return 1
  fi

  if [ "$actual" != "$expected" ]; then
    err "SHA-256 mismatch for $(basename "$file"): expected $expected, got $actual"
    exit 1
  fi
}

install_prebuilt() {
  arch="$1"
  case "$arch" in
    x86_64|amd64) asset="iosforge-linux-x86_64.tar.gz" ;;
    *)
      return 1
      ;;
  esac

  need_cmd curl || return 1
  need_cmd tar || return 1

  if [ "$VERSION" = "latest" ]; then
    base_url="https://github.com/${REPO}/releases/latest/download"
  else
    base_url="https://github.com/${REPO}/releases/download/${VERSION}"
  fi

  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT INT TERM

  say "Downloading ${asset} (${VERSION})..."
  if ! curl -fsSL -o "$tmp/$asset" "${base_url}/${asset}"; then
    rm -rf "$tmp"
    trap - EXIT INT TERM
    return 1
  fi
  if ! curl -fsSL -o "$tmp/SHA256SUMS" "${base_url}/SHA256SUMS"; then
    err "downloaded archive, but SHA256SUMS was unavailable; refusing unverified binary"
    rm -rf "$tmp"
    trap - EXIT INT TERM
    return 1
  fi

  # `set -e` is off inside `if ! install_prebuilt`, so every failure needs its own exit.
  verify_sha256 "$tmp/$asset" "$tmp/SHA256SUMS" || exit 1
  tar xzf "$tmp/$asset" -C "$tmp" || exit 1

  if [ ! -f "$tmp/iosforge" ]; then
    err "release archive did not contain the iosforge binary"
    rm -rf "$tmp"
    trap - EXIT INT TERM
    return 1
  fi

  mkdir -p "$BIN_DIR" || exit 1
  install -m 755 "$tmp/iosforge" "$BIN_DIR/iosforge" || exit 1
  rm -rf "$tmp"
  trap - EXIT INT TERM
  return 0
}

install_from_source() {
  src_dir="${1:-}"

  if [ -f "$HOME/.cargo/env" ]; then
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  fi

  if ! command -v cargo >/dev/null 2>&1; then
    err "Rust/Cargo is required to build from source. Install via https://rustup.rs"
    exit 1
  fi

  tmp=""
  if [ -z "$src_dir" ]; then
    need_cmd git || exit 1
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT INT TERM
    say "Cloning ${REPO_URL}..."
    if [ "$VERSION" != "latest" ]; then
      git clone --depth 1 --branch "$VERSION" "$REPO_URL" "$tmp/iosforge"
    else
      git clone --depth 1 "$REPO_URL" "$tmp/iosforge"
    fi
    src_dir="$tmp/iosforge"
  fi

  say "Building iosforge from source (release)..."
  (cd "$src_dir" && cargo build --release --locked -p iosforge-cli)
  mkdir -p "$BIN_DIR"
  install -m 755 "$src_dir/target/release/iosforge" "$BIN_DIR/iosforge"

  if [ -n "$tmp" ]; then
    rm -rf "$tmp"
    trap - EXIT INT TERM
  fi
}

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  MINGW*|MSYS*|CYGWIN*)
    say "Detected Windows shell (${OS}). Delegating to the WSL 2 PowerShell installer..."
    if command -v powershell.exe >/dev/null 2>&1; then
      exec powershell.exe -NoProfile -ExecutionPolicy Bypass -Command \
        "irm https://raw.githubusercontent.com/${REPO}/main/install.ps1 | iex"
    else
      err "Run this in PowerShell on Windows 10/11:"
      echo "  irm https://raw.githubusercontent.com/${REPO}/main/install.ps1 | iex" >&2
      exit 1
    fi
    ;;
  Darwin)
    if [ "$FROM_SOURCE" -ne 1 ]; then
      err "iosforge is for building iOS apps on Linux and Windows (WSL 2) without a Mac."
      echo "Pass --from-source if you still want to compile the CLI on macOS." >&2
      exit 1
    fi
    ;;
  Linux)
    ;;
  *)
    err "unsupported operating system: $OS"
    exit 1
    ;;
esac

# Detect if executed directly from a local repository checkout.
LOCAL_SRC=""
case "$(basename -- "$0")" in
  sh|bash|dash|zsh|ash|ksh|-*) ;;
  *)
    if [ -f "$0" ]; then
      script_dir="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
      if [ -f "$script_dir/Cargo.toml" ] && [ -d "$script_dir/crates/iosforge-cli" ]; then
        LOCAL_SRC="$script_dir"
      fi
    fi
    ;;
esac

if [ -n "$LOCAL_SRC" ]; then
  install_from_source "$LOCAL_SRC"
elif [ "$FROM_SOURCE" -eq 1 ]; then
  install_from_source ""
else
  if ! install_prebuilt "$ARCH"; then
    say "No prebuilt binary available for ${OS}/${ARCH}; falling back to building from source..."
    install_from_source ""
  fi
fi

echo "Installed iosforge -> $BIN_DIR/iosforge ($("$BIN_DIR/iosforge" --version 2>/dev/null || echo ok))"

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    echo
    echo "Add $BIN_DIR to your PATH (for example in ~/.bashrc or ~/.zshrc):"
    if [ "$BIN_DIR" = "$HOME/.local/bin" ]; then
      echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
    else
      echo "  export PATH=\"${BIN_DIR}:\$PATH\""
    fi
    ;;
esac

echo
echo "Next: run 'iosforge doctor', then 'iosforge ui'."
