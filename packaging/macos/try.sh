#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."

APP="/Applications/EditAR.app"
SIGNER="target/release/editar-release"
SERVED="$PWD/target/try"
SHOTS="$PWD/dist/shots"
PROJECT="$HOME/shop"
STATE="$HOME/.local/state/editar/state.json"
SETTINGS="$HOME/.config/editar/settings.json"
PORT=8977
mkdir -p "$SERVED" "$SHOTS" "$PROJECT/src"

shot() { screencapture -x "$SHOTS/$1.png"; }
installed() { /usr/libexec/PlistBuddy -c "Print CFBundleShortVersionString" "$APP/Contents/Info.plist"; }
running() { pgrep -f "$APP/Contents/MacOS/editar" >/dev/null; }
press() { osascript -e "tell application \"System Events\" to $1"; sleep "${2:-1}"; }
stop() {
  pkill -f "$APP/Contents/MacOS/editar" || true
  sleep 2
}
start() {
  open --env EDITAR_UPDATE_URL="http://127.0.0.1:$PORT/$1" --env EDITAR_UPDATE_KEY="$PUBKEY" -a "$APP" "${@:2}"
  sleep 12
  running || { echo "EditAR is not running" >&2; exit 1; }
}
update() {
  press 'key code 122' 2
  press 'keystroke "update editar and restart"' 2
  shot "$1-command"
  press 'key code 36' 4
  shot "$1-working"
  sleep 25
}

printf 'export const total = (cart: number[]) => cart.reduce((sum, price) => sum + price, 0);\n' > "$PROJECT/src/cart.ts"
printf '# Shop\n\nA small project to try EditAR.\n' > "$PROJECT/README.md"

hdiutil attach -nobrowse -readonly dist/EditAR-0.1.0-macos-arm64.dmg
rm -rf "$APP"
cp -R /Volumes/EditAR/EditAR.app "$APP"
hdiutil detach /Volumes/EditAR

umask 077
"$SIGNER" keygen > "$SERVED/key"
PUBKEY=$(awk '/^public/{print $2}' "$SERVED/key")
cp dist/EditAR-9.9.9-macos-arm64.tar.gz "$SERVED/good.tar.gz"
rm -rf "$SERVED/broken"
mkdir -p "$SERVED/broken"
cp -R "$APP" "$SERVED/broken/EditAR.app"
printf '#!/bin/sh\nexit 3\n' > "$SERVED/broken/EditAR.app/Contents/MacOS/editar"
tar -czf "$SERVED/broken.tar.gz" -C "$SERVED/broken" EditAR.app
for kind in good broken; do
  "$SIGNER" sign --version 9.9.9 --key "$SERVED/key" --base-url "http://127.0.0.1:$PORT" \
    --artifact "editar-macos-arm64=$SERVED/$kind.tar.gz" --out "$SERVED/$kind.json"
done
python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$SERVED" >/dev/null 2>&1 &
SERVER=$!
trap 'kill $SERVER' EXIT

"$APP/Contents/MacOS/editar" --supervise $$ 0 /bin/echo helper > "$SERVED/helper" &
HELPER=$!
sleep 5
if kill -0 "$HELPER" 2>/dev/null; then
  echo "the helper process never ends" >&2
  exit 1
fi
grep -q helper "$SERVED/helper"

open -a Calendar
sleep 6
rm -rf "$HOME/.config/editar" "$HOME/.local/state/editar"
start broken.json
shot 1-welcome
stop

mkdir -p "$(dirname "$SETTINGS")"
printf '{ "glass": true, "glass_opacity": 0.7 }\n' > "$SETTINGS"
start broken.json
open -a "$APP" "$PROJECT/src/cart.ts"
sleep 4
shot 2-glass

update 3-broken
shot 3-broken
[ "$(installed)" = 0.1.0 ] || { echo "a broken update was kept" >&2; exit 1; }
running || { echo "EditAR closed after a broken update" >&2; exit 1; }
stop

printf '{ "glass": false }\n' > "$SETTINGS"
start good.json
shot 4-available
osascript -e 'tell application "System Events" to tell process "EditAR" to click menu item "About EditAR" of menu 1 of menu bar item "EditAR" of menu bar 1'
sleep 2
shot 4-menu
update 5-good
shot 5-updated
[ "$(installed)" = 9.9.9 ] || { echo "the update was not installed" >&2; exit 1; }
running || { echo "the new version is not running" >&2; exit 1; }
grep -q '"version": "9.9.9"' "$STATE"
codesign --verify --deep "$APP"
[ -z "$(find /Applications -maxdepth 1 -name '.editar-update*')" ]
stop
echo "installed, opened, recovered from a broken update and updated"
