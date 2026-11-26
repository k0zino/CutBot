#!/usr/bin/env bash
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
CUTECUBE_ROOT=${CUTECUBE_ROOT:-$ROOT/../CuteCube/cutecube}
CUTECUBE_DATA=${CUTECUBE_DATA:-$ROOT/.runtime/cutecube-data}
PORT=${CUTECUBE_PORT:-8791}
if [[ ! -f "$CUTECUBE_ROOT/studio/server.mjs" ]]; then
  echo "CuteCube was not found at $CUTECUBE_ROOT; set CUTECUBE_ROOT." >&2
  exit 2
fi
mkdir -p "$CUTECUBE_DATA/studio"
CUTECUBE_DATA="$CUTECUBE_DATA" python3 - <<'PY'
from pathlib import Path
import os, secrets
root = Path(os.environ['CUTECUBE_DATA'])
token = root / 'studio' / '.mcp-token'
if not token.exists():
    token.write_text(secrets.token_hex(32) + '\n' + secrets.token_hex(32) + '\n')
    os.chmod(token, 0o600)
PY
echo "CuteCube isolated MCP → http://127.0.0.1:$PORT/mcp"
echo "Data → $CUTECUBE_DATA (CutBot reads the token without printing it)"
exec env CUTECUBE_ROOT="$CUTECUBE_ROOT" CUTECUBE_DATA="$CUTECUBE_DATA" CUTECUBE_USAGE_DISABLED=1 \
  node "$CUTECUBE_ROOT/studio/server.mjs" "$PORT"
