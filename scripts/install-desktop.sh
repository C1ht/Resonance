#!/usr/bin/env bash
# Builds and installs the pure-Rust Resonance for the current user, so it shows
# up in app launchers (rofi, wofi, fuzzel, KDE/GNOME menus…) as "Resonance (Rust)".
# It installs alongside the Tauri version (binary: resonance-rust).
#   ./scripts/install-desktop.sh            build (release) + install
#   ./scripts/install-desktop.sh --no-build install the existing release build
#   ./scripts/install-desktop.sh --remove   uninstall
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_SRC="$ROOT/target/release/resonance"
ICONS_SRC="$ROOT/assets/app-icons"

BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
APPS_DIR="$DATA_DIR/applications"
ICON_DIR="$DATA_DIR/icons/hicolor"
DESKTOP_FILE="$APPS_DIR/resonance-rust.desktop"

refresh_caches() {
  command -v update-desktop-database >/dev/null && update-desktop-database "$APPS_DIR" 2>/dev/null || true
  command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t -f "$ICON_DIR" 2>/dev/null || true
}

if [[ "${1:-}" == "--remove" ]]; then
  rm -f -- "$BIN_DIR/resonance-rust" "$DESKTOP_FILE"
  for size in 32 64 128 256 512; do
    rm -f -- "$ICON_DIR/${size}x${size}/apps/resonance-rust.png"
  done
  refresh_caches
  echo "Removed Resonance (Rust) from $BIN_DIR and the app launcher."
  exit 0
fi

if [[ "${1:-}" != "--no-build" ]]; then
  (cd "$ROOT" && cargo build --release)
fi
if [[ ! -x "$BIN_SRC" ]]; then
  echo "No release build found at $BIN_SRC — run 'cargo build --release' first." >&2
  exit 1
fi

install -Dm755 "$BIN_SRC" "$BIN_DIR/resonance-rust"

install -Dm644 "$ICONS_SRC/32x32.png"      "$ICON_DIR/32x32/apps/resonance-rust.png"
install -Dm644 "$ICONS_SRC/64x64.png"      "$ICON_DIR/64x64/apps/resonance-rust.png"
install -Dm644 "$ICONS_SRC/128x128.png"    "$ICON_DIR/128x128/apps/resonance-rust.png"
install -Dm644 "$ICONS_SRC/128x128@2x.png" "$ICON_DIR/256x256/apps/resonance-rust.png"
install -Dm644 "$ICONS_SRC/icon.png"       "$ICON_DIR/512x512/apps/resonance-rust.png"

# absolute Exec path: ~/.local/bin isn't always on PATH
mkdir -p "$APPS_DIR"
cat > "$DESKTOP_FILE" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Resonance (Rust)
GenericName=Music Player
Comment=A Subsonic / Navidrome music player (native GPUI build)
Exec=$BIN_DIR/resonance-rust
TryExec=$BIN_DIR/resonance-rust
Icon=resonance-rust
Terminal=false
Categories=AudioVideo;Audio;Music;Player;
StartupWMClass=resonance-rust
DESKTOP

refresh_caches
echo "Installed Resonance (Rust): $BIN_DIR/resonance-rust and the app launcher entry."
