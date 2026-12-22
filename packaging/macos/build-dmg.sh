#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."

VERSION="${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
ARCH="$(uname -m)"
BINARY="target/release/editar"
ICON="packaging/macos/EditAR-legacy.png"
ICON_COMPOSER="packaging/macos/EditAR.icon"
WORK="target/macos"
APP="$WORK/EditAR.app"
STAGE="$WORK/dmg"
DMG="dist/EditAR-${VERSION}-macos-${ARCH}.dmg"
PAYLOAD="dist/EditAR-${VERSION}-macos-${ARCH}.tar.gz"
IDENTITY="${CODESIGN_IDENTITY:--}"

[ "$(uname -s)" = "Darwin" ] || { echo "this script runs on macOS" >&2; exit 1; }
[ -x "$BINARY" ] || { echo "missing $BINARY; build it first with: cargo build --release -p editar" >&2; exit 1; }

rm -rf "$WORK"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$STAGE/.background" dist

install -m 755 "$BINARY" "$APP/Contents/MacOS/editar"
packaging/macos/check-libraries.sh "$APP/Contents/MacOS/editar"

ICONSET="$WORK/EditAR.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$ICON" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$ICON" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/EditAR.icns"

ICON_NAME_KEY=""
if ACTOOL="$(xcrun --find actool 2>/dev/null)" \
  && "$ACTOOL" "$ICON_COMPOSER" \
    --compile "$APP/Contents/Resources" \
    --output-format human-readable-text --notices --warnings --errors \
    --output-partial-info-plist "$WORK/icon-partial.plist" \
    --app-icon EditAR --include-all-app-icons \
    --enable-on-demand-resources NO \
    --development-region en \
    --target-device mac \
    --minimum-deployment-target 12.0 \
    --platform macosx \
  && [ -f "$APP/Contents/Resources/Assets.car" ]; then
  iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/EditAR.icns"
  ICON_NAME_KEY="<key>CFBundleIconName</key><string>EditAR</string>"
else
  rm -f "$APP/Contents/Resources/Assets.car"
  echo "no actool from Xcode 26: EditAR.app gets only the classic icon" >&2
fi

sed "s|@VERSION@|${VERSION}|; s|@ICON@|${ICON_NAME_KEY}|" assets/macos/Info.plist > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"

codesign --force --deep --options runtime --sign "$IDENTITY" "$APP"

cp -R "$APP" "$STAGE/EditAR.app"
rm -f "$PAYLOAD"
tar -czf "$PAYLOAD" -C "$WORK" EditAR.app
ln -s /Applications "$STAGE/Applications"
tiffutil -cathidpicheck packaging/macos/background.png "packaging/macos/background@2x.png" \
  -out "$STAGE/.background/background.tiff"

RW="$WORK/EditAR-rw.dmg"
hdiutil create -volname "EditAR" -srcfolder "$STAGE" -fs HFS+ -format UDRW -ov "$RW" >/dev/null
DEVICE="$(hdiutil attach -readwrite -noverify -noautoopen "$RW" | awk '/Apple_HFS/ {print $1}')"

layout() {
  osascript <<'SCRIPT'
tell application "Finder"
  tell disk "EditAR"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set the bounds of container window to {200, 120, 860, 568}
    set viewOptions to the icon view options of container window
    set arrangement of viewOptions to not arranged
    set icon size of viewOptions to 128
    set text size of viewOptions to 13
    set background picture of viewOptions to file ".background:background.tiff"
    set position of item "EditAR.app" of container window to {170, 205}
    set position of item "Applications" of container window to {490, 205}
    close
    open
    update without registering applications
    delay 2
    close
  end tell
end tell
SCRIPT
}
layout || { sleep 5; layout; } || echo "warning: Finder layout was not applied" >&2

sync
hdiutil detach "$DEVICE" >/dev/null || { sleep 3; hdiutil detach -force "$DEVICE" >/dev/null; }
rm -f "$DMG"
hdiutil convert "$RW" -format UDZO -imagekey zlib-level=9 -o "$DMG" >/dev/null
codesign --force --sign "$IDENTITY" "$DMG"
ls -lh "$DMG" "$PAYLOAD"
