#!/usr/bin/env bash
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
VERSION=${EFFECTCRAFT_VERSION:-0.25.1}
ARCH=$(uname -m)
if [[ "$ARCH" != "x86_64" ]]; then
  echo "This pinned helper currently supports Linux x86_64; set EFFECTCRAFT_CLI on $ARCH." >&2
  exit 2
fi
if [[ "$VERSION" != "0.25.1" ]]; then
  echo "Update the reviewed SHA256 before using a different EffectCraft version." >&2
  exit 2
fi
BIN="$ROOT/.runtime/effectcraft/bin/effectcraft-cli"
if [[ -x "$BIN" ]]; then
  "$BIN" --version
  exit 0
fi
ARCHIVE="$ROOT/.cache/effectcraft-$VERSION-linux-x86_64.tar.gz"
SHA256=6f29ff7e0359909fe1dbf6fd3cfd8430a0362349b612c5eb2cfc8fee7b9e2760
mkdir -p "$ROOT/.cache" "$ROOT/.runtime/effectcraft"
if [[ ! -f "$ARCHIVE" ]]; then
  curl -fL --retry 2 "https://github.com/storytold/effectcraft/releases/download/v$VERSION/effectcraft-$VERSION-linux-x86_64.tar.gz" -o "$ARCHIVE"
fi
echo "$SHA256  $ARCHIVE" | sha256sum -c -
tar -xzf "$ARCHIVE" -C "$ROOT/.runtime/effectcraft" --strip-components=1
"$BIN" --version
