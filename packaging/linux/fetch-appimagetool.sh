#!/usr/bin/env bash
set -euo pipefail

DIR="${1:?usage: fetch-appimagetool.sh DIR}"
TOOL_URL="https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage"
TOOL_SHA256="ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0"
RUNTIME_URL="https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64"
RUNTIME_SHA256="2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d"

STORE="$DIR/.appimagetool"
mkdir -p "$STORE"
STORE="$(cd "$STORE" && pwd)"

fetch() {
  local url="$1" sha="$2" out="$3"
  if [ -f "$out" ] && echo "$sha  $out" | sha256sum -c --status; then
    return
  fi
  curl -fsSL --retry 3 -o "$out.part" "$url"
  if ! echo "$sha  $out.part" | sha256sum -c --status; then
    rm -f "$out.part"
    echo "checksum mismatch for $url" >&2
    exit 1
  fi
  mv "$out.part" "$out"
}

fetch "$TOOL_URL" "$TOOL_SHA256" "$STORE/appimagetool-1.9.1"
fetch "$RUNTIME_URL" "$RUNTIME_SHA256" "$STORE/runtime-x86_64"
chmod 755 "$STORE/appimagetool-1.9.1"

cat > "$DIR/appimagetool" <<EOF
#!/bin/sh
export APPIMAGE_EXTRACT_AND_RUN=1
exec "$STORE/appimagetool-1.9.1" --runtime-file "$STORE/runtime-x86_64" "\$@"
EOF
chmod 755 "$DIR/appimagetool"
echo "appimagetool 1.9.1 and runtime 20251108 ready in $DIR"
