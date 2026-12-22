#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."

VERSION="${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
BINARY="${BINARY:-target/release/editar}"
APP="dev.editar.EditAR"
APPDIR="target/appimage/EditAR.AppDir"
OUTPUT="dist/EditAR-${VERSION}-x86_64.AppImage"
TOOL="${APPIMAGETOOL:-target/appimage/appimagetool}"

[ -x "$BINARY" ] || { echo "missing $BINARY; build it first with: cargo build --release -p editar" >&2; exit 1; }

rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/share/icons" dist

install -Dm755 "$BINARY" "$APPDIR/usr/bin/editar"
install -Dm644 "assets/linux/$APP.desktop" "$APPDIR/usr/share/applications/$APP.desktop"
install -Dm644 assets/linux/editar-mime.xml "$APPDIR/usr/share/mime/packages/editar-mime.xml"
cp -R assets/linux/hicolor "$APPDIR/usr/share/icons/hicolor"
cp "assets/linux/$APP.desktop" "$APPDIR/$APP.desktop"
cp assets/linux/hicolor/256x256/apps/editar.png "$APPDIR/editar.png"
ln -s editar.png "$APPDIR/.DirIcon"
ln -s usr/bin/editar "$APPDIR/AppRun"

if [ -z "${APPIMAGETOOL:-}" ]; then
  packaging/linux/fetch-appimagetool.sh target/appimage
fi

rm -f "$OUTPUT"
ARCH=x86_64 "$TOOL" --no-appstream "$APPDIR" "$OUTPUT"
ls -la "$OUTPUT"
