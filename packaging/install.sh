#!/usr/bin/env bash
# Installs Resonance from this archive for the current user (no root needed):
# the binary to ~/.local/bin, plus the app launcher entry and icons.
#   ./install.sh           install
#   ./install.sh --remove  uninstall
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
APPS="$DATA_DIR/applications"
ICONS="$DATA_DIR/icons/hicolor"

refresh() {
  command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" 2>/dev/null || true
  command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t -f "$ICONS" 2>/dev/null || true
}

if [[ "${1:-}" == "--remove" ]]; then
  rm -f -- "$BIN_DIR/resonance" "$APPS/resonance-rust.desktop"
  for s in 32 64 128 256 512; do rm -f -- "$ICONS/${s}x${s}/apps/resonance-rust.png"; done
  refresh
  echo "Resonance removed."
  exit 0
fi

install -Dm755 "$HERE/resonance" "$BIN_DIR/resonance"
install -Dm644 "$HERE/icons/32x32.png" "$ICONS/32x32/apps/resonance-rust.png"
install -Dm644 "$HERE/icons/64x64.png" "$ICONS/64x64/apps/resonance-rust.png"
install -Dm644 "$HERE/icons/128x128.png" "$ICONS/128x128/apps/resonance-rust.png"
install -Dm644 "$HERE/icons/128x128@2x.png" "$ICONS/256x256/apps/resonance-rust.png"
install -Dm644 "$HERE/icons/icon.png" "$ICONS/512x512/apps/resonance-rust.png"
# absolute Exec path: ~/.local/bin isn't on every PATH
mkdir -p "$APPS"
sed -e "s|^Exec=.*|Exec=$BIN_DIR/resonance %U|" -e "s|^TryExec=.*|TryExec=$BIN_DIR/resonance|" \
  "$HERE/resonance-rust.desktop" > "$APPS/resonance-rust.desktop"
refresh
echo "Resonance installed: $BIN_DIR/resonance (and in your app launcher)."
