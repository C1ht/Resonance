#!/usr/bin/env bash
# Builds the release binary and every Linux package into dist/:
#   resonance-<ver>-x86_64-linux.tar.gz   portable archive (any distro)
#   resonance_<ver>-1_amd64.deb           Debian / Ubuntu / Mint / Pop!_OS
#   resonance-<ver>-1.x86_64.rpm          Fedora / openSUSE / RHEL
#   Resonance-<ver>-x86_64.AppImage       runs anywhere, no install
# Needs: Rust, cargo-deb, cargo-generate-rpm, python3, curl. Used by the release
# workflow inside a Debian 12 container (old glibc = runs on most distros).
set -euo pipefail
cd "$(dirname "$0")/.."
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf dist && mkdir -p dist

python3 packaging/third_party_licenses.py THIRD_PARTY_LICENSES.md
cargo build --release --locked
strip target/release/resonance || true

# portable archive with a per-user installer
T="resonance-$VER-x86_64-linux"
mkdir -p "dist/$T/icons"
cp target/release/resonance packaging/resonance-rust.desktop LICENSE NOTICE THIRD_PARTY_LICENSES.md README.md "dist/$T/"
cp assets/app-icons/*.png "dist/$T/icons/"
cp packaging/install.sh "dist/$T/install.sh"
chmod +x "dist/$T/install.sh"
tar -C dist -czf "dist/$T.tar.gz" "$T"
rm -rf "dist/$T"

# .deb and .rpm
cargo deb --no-build --no-strip --output dist/
cargo generate-rpm --output dist/

# AppImage
APPDIR=$(mktemp -d)/Resonance.AppDir
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
cp target/release/resonance "$APPDIR/usr/bin/"
cp packaging/resonance-rust.desktop "$APPDIR/usr/share/applications/"
cp packaging/resonance-rust.desktop "$APPDIR/resonance-rust.desktop"
cp assets/app-icons/128x128@2x.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/resonance-rust.png"
cp assets/app-icons/128x128@2x.png "$APPDIR/resonance-rust.png"
ln -s usr/bin/resonance "$APPDIR/AppRun"
TOOL=$(mktemp -d)/appimagetool
curl -fsSL -o "$TOOL" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
chmod +x "$TOOL"
ARCH=x86_64 "$TOOL" --appimage-extract-and-run "$APPDIR" "dist/Resonance-$VER-x86_64.AppImage"

(cd dist && sha256sum ./* > SHA256SUMS)
ls -la dist
