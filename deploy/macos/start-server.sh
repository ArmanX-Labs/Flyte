#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
export SERVER_ONLY=1
export PORT="${PORT:-3000}"
export FRONTEND_DIST="${FRONTEND_DIST:-$ROOT_DIR/frontend/dist}"

BIN="$ROOT_DIR/target/release/mycloud"
if [ ! -x "$BIN" ]; then
  echo "Release binary not found at $BIN. Building..."
  cd "$ROOT_DIR"
  cargo build --release
fi

echo "Starting Flyte headless server on http://127.0.0.1:$PORT"
exec "$BIN"
