#!/usr/bin/env bash
set -euo pipefail

PORT="${PORT:-3000}"
exec /opt/homebrew/bin/cloudflared tunnel --no-autoupdate --url "http://127.0.0.1:$PORT"
