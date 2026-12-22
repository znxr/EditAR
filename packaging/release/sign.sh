#!/usr/bin/env bash
set -euo pipefail

SIGNER="${1:?usage: sign.sh SIGNER KEY_FILE VERSION BASE_URL DIST}"
KEY="${2:?}"
VERSION="${3:?}"
BASE="${4:?}"
DIST="${5:?}"

APPIMAGE="$DIST/EditAR-$VERSION-x86_64.AppImage"
SETUP="$DIST/EditAR-$VERSION-windows-x64-setup.exe"
PAYLOAD="$DIST/EditAR-$VERSION-macos-arm64.tar.gz"
DMG="$DIST/EditAR-$VERSION-macos-arm64.dmg"

for file in "$APPIMAGE" "$SETUP" "$PAYLOAD" "$DMG"; do
  [ -f "$file" ] || { echo "missing $file" >&2; exit 1; }
done

"$SIGNER" sign --version "$VERSION" --key "$KEY" --base-url "$BASE" \
  --artifact "editar-linux-x64=$APPIMAGE" \
  --artifact "editar-windows-x64=$SETUP" \
  --artifact "editar-macos-arm64=$PAYLOAD" \
  --out "$DIST/editar.json"

(cd "$DIST" && sha256sum EditAR-* > SHA256SUMS)
