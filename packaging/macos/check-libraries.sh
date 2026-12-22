#!/usr/bin/env bash
set -euo pipefail

[ "$#" -gt 0 ] || { echo "usage: $0 <binary>..." >&2; exit 2; }

for binary in "$@"; do
  libraries="$("${OTOOL:-otool}" -L "$binary" | tail -n +2)"
  [ -n "$libraries" ] || { echo "no libraries listed for $binary" >&2; exit 1; }
  if grep -vE '^[[:space:]]+(/usr/lib/|/System/Library/)' <<<"$libraries"; then
    echo "$binary needs the libraries above, which are not part of macOS" >&2
    exit 1
  fi
done
