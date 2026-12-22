#!/usr/bin/env bash
set -euo pipefail

SIGNER="${1:?usage: check.sh SIGNER PUBKEY VERSION DIST}"
PUBKEY="${2:?}"
VERSION="${3:?}"
DIST="${4:?}"

"$SIGNER" verify --pubkey "$PUBKEY" "$DIST/editar.json"
(cd "$DIST" && sha256sum -c SHA256SUMS)

python3 - "$DIST" "$VERSION" <<'PY'
import hashlib
import json
import os
import sys

dist, version = sys.argv[1], sys.argv[2]
manifest = json.load(open(os.path.join(dist, "editar.json")))
assert manifest["version"] == version, f"editar.json says {manifest['version']}"
assert manifest["protocol"] == 1, f"protocol {manifest['protocol']}"
expected = {
    "editar-linux-x64": f"EditAR-{version}-x86_64.AppImage",
    "editar-windows-x64": f"EditAR-{version}-windows-x64-setup.exe",
    "editar-macos-arm64": f"EditAR-{version}-macos-arm64.tar.gz",
}
assert set(manifest["artifacts"]) == set(expected), sorted(manifest["artifacts"])
for kind, name in expected.items():
    artifact = manifest["artifacts"][kind]
    assert artifact["url"].startswith("https://"), artifact["url"]
    assert artifact["url"].rsplit("/", 1)[-1] == name, artifact["url"]
    path = os.path.join(dist, name)
    data = open(path, "rb").read()
    assert artifact["size"] == len(data), f"{kind}: size"
    assert artifact["sha256"] == hashlib.sha256(data).hexdigest(), f"{kind}: sha256"
    print(f"{kind}: {name} {len(data)} bytes, checksum matches")
PY
