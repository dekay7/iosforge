#!/usr/bin/env bash
# Build and install the Rust iosforge CLI on Linux or Windows WSL 2 (no root required).
# Usage:
#   ./install.sh
set -euo pipefail

BIN_DIR="$HOME/.local/bin"
mkdir -p "$BIN_DIR"

if [ -f "$HOME/.cargo/env" ]; then
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "error: Rust/Cargo is required to build from source. Install via https://rustup.rs" >&2
  exit 1
fi

SCRIPT_DIR=""
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
  SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

if [ -n "$SCRIPT_DIR" ] && [ -f "$SCRIPT_DIR/Cargo.toml" ]; then
  SRC_DIR="$SCRIPT_DIR"
else
  REPO_URL="${IOSFORGE_REPO_URL:-https://github.com/dekay7/iosforge.git}"
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  git clone --depth 1 "$REPO_URL" "$TMP/iosforge"
  SRC_DIR="$TMP/iosforge"
fi

echo "==> Building iosforge (release)..."
(cd "$SRC_DIR" && cargo build --release -p iosforge-cli)
install -m 755 "$SRC_DIR/target/release/iosforge" "$BIN_DIR/iosforge"

echo "Installed iosforge -> $BIN_DIR/iosforge"

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    echo "Add $BIN_DIR to your PATH (for example in ~/.bashrc or ~/.zshrc):"
    echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
    ;;
esac

echo
echo "Next: run 'iosforge doctor', then 'iosforge ui'."
