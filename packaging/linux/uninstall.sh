#!/usr/bin/env bash
set -euo pipefail

MODE="user"
PREFIX=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --user) MODE="user"; shift ;;
    --system) MODE="system"; shift ;;
    --prefix) PREFIX="${2:?--prefix requires a directory}"; shift 2 ;;
    -h|--help)
      echo "Usage: ./packaging/linux/uninstall.sh [--user | --system | --prefix DIR]"
      exit 0
      ;;
    *) echo "Unknown option: $1" >&2; exit 1 ;;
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

rm -f "${BIN_DIR}/rustwave"
rm -f "${DATA_DIR}/applications/rustwave.desktop"
rm -f "${DATA_DIR}/metainfo/app.rustwave.RustWave.metainfo.xml"
for size in 48 64 128 256 512 1024; do
  rm -f "${DATA_DIR}/icons/hicolor/${size}x${size}/apps/rustwave.png"
done

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "${DATA_DIR}/applications" 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "${DATA_DIR}/icons/hicolor" 2>/dev/null || true
fi
if command -v kbuildsycoca6 >/dev/null 2>&1; then
  kbuildsycoca6 --noincremental 2>/dev/null || true
elif command -v kbuildsycoca5 >/dev/null 2>&1; then
  kbuildsycoca5 --noincremental 2>/dev/null || true
fi

echo "Removed RustWave from ${BIN_DIR} and ${DATA_DIR}."
