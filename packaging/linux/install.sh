#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

MODE="user"
PREFIX=""
DO_BUILD=1
CARGO_OFFLINE=0

usage() {
  cat <<'EOF'
Usage: ./packaging/linux/install.sh [OPTIONS]

Builds (if needed) and installs RustWave plus its Linux launcher entry and icons
so it appears in KDE Kickoff/KRunner, Noctalia launcher, GNOME, Rofi, Fuzzel, etc.

Options:
  --user            Install into ~/.local (default, no root required)
  --system          Install system-wide into /usr/local (run with sudo if needed)
  --prefix DIR      Install into custom prefix (DIR/bin, DIR/share)
  --no-build        Skip cargo build and install an existing release/debug binary
  --offline         Pass --offline to cargo build
  -h, --help        Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --user) MODE="user"; shift ;;
    --system) MODE="system"; shift ;;
    --prefix) PREFIX="${2:?--prefix requires a directory}"; shift 2 ;;
    --no-build) DO_BUILD=0; shift ;;
    --offline) CARGO_OFFLINE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage; exit 1 ;;
  esac
done

if [[ -n "$PREFIX" ]]; then
  BIN_DIR="${PREFIX}/bin"
  DATA_DIR="${PREFIX}/share"
elif [[ "$MODE" == "system" ]]; then
  BIN_DIR="/usr/local/bin"
  DATA_DIR="/usr/local/share"
else
  BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
  DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
fi

cd "$REPO_ROOT"

if [[ "$DO_BUILD" -eq 1 ]]; then
  echo "==> Building RustWave (release)..."
  CARGO_ARGS=(build --release --bin rustwave)
  if [[ "$CARGO_OFFLINE" -eq 1 ]]; then
    CARGO_ARGS+=(--offline)
  fi
  cargo "${CARGO_ARGS[@]}"
  SRC_BIN="${REPO_ROOT}/target/release/rustwave"
else
  if [[ -x "${REPO_ROOT}/target/release/rustwave" ]]; then
    SRC_BIN="${REPO_ROOT}/target/release/rustwave"
  elif [[ -x "${REPO_ROOT}/target/debug/rustwave" ]]; then
    SRC_BIN="${REPO_ROOT}/target/debug/rustwave"
  else
    echo "Error: no compiled rustwave binary found under target/release or target/debug." >&2
    echo "Run without --no-build or run 'cargo build --release --bin rustwave' first." >&2
    exit 1
  fi
fi

TARGET_BIN="${BIN_DIR}/rustwave"
APPS_DIR="${DATA_DIR}/applications"
META_DIR="${DATA_DIR}/metainfo"
ICON_BASE="${DATA_DIR}/icons/hicolor"

echo "==> Installing binary to ${TARGET_BIN}"
install -Dm755 "$SRC_BIN" "$TARGET_BIN"

echo "==> Installing launcher entry to ${APPS_DIR}/rustwave.desktop"
mkdir -p "$APPS_DIR" "$META_DIR"
# Use explicit resolved binary path so GUI launchers (KDE KRunner/Kickoff, Noctalia,
# GNOME, Fuzzel, Rofi) work even when ~/.local/bin is not in systemd's session PATH.
sed "s|^Exec=rustwave$|Exec=${TARGET_BIN}|" \
  "${SCRIPT_DIR}/rustwave.desktop" > "${APPS_DIR}/rustwave.desktop"
chmod 644 "${APPS_DIR}/rustwave.desktop"

install -Dm644 \
  "${SCRIPT_DIR}/app.rustwave.RustWave.metainfo.xml" \
  "${META_DIR}/app.rustwave.RustWave.metainfo.xml"

echo "==> Installing application icons into ${ICON_BASE}"
for size in 48 64 128 256 512; do
  SRC_ICON="${REPO_ROOT}/assets/icons/rustwave-${size}.png"
  if [[ -f "$SRC_ICON" ]]; then
    install -Dm644 "$SRC_ICON" "${ICON_BASE}/${size}x${size}/apps/rustwave.png"
  fi
done
if [[ -f "${REPO_ROOT}/assets/brand/rustwave-logo.png" ]]; then
  install -Dm644 \
    "${REPO_ROOT}/assets/brand/rustwave-logo.png" \
    "${ICON_BASE}/1024x1024/apps/rustwave.png"
fi

echo "==> Refreshing desktop & icon caches"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APPS_DIR" 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$ICON_BASE" 2>/dev/null || true
fi
if command -v kbuildsycoca6 >/dev/null 2>&1; then
  kbuildsycoca6 --noincremental 2>/dev/null || true
elif command -v kbuildsycoca5 >/dev/null 2>&1; then
  kbuildsycoca5 --noincremental 2>/dev/null || true
fi

echo ""
echo "RustWave installed successfully!"
echo "  Binary:   ${TARGET_BIN}"
echo "  Launcher: ${APPS_DIR}/rustwave.desktop"
if [[ ":${PATH}:" != *":${BIN_DIR}:"* ]]; then
  echo ""
  echo "Note: ${BIN_DIR} is not currently in your shell \$PATH."
  echo "GUI launchers already work via the full Exec path, and to run 'rustwave' from terminal add:"
  echo "  export PATH=\"${BIN_DIR}:\$PATH\""
fi
