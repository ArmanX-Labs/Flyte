#!/usr/bin/env bash
set -euo pipefail

PLIST_DIR="$HOME/Library/LaunchAgents"
PLIST_PATH="$PLIST_DIR/com.flyte.tunnel.plist"
LOG_DIR="$HOME/Library/Logs/Flyte"
LOG_FILE="$LOG_DIR/tunnel.log"

mkdir -p "$PLIST_DIR" "$LOG_DIR"
: > "$LOG_FILE"

cat > "$PLIST_PATH" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.flyte.tunnel</string>
    <key>ProgramArguments</key>
    <array>
        <string>/opt/homebrew/bin/cloudflared</string>
        <string>tunnel</string>
        <string>--no-autoupdate</string>
        <string>--url</string>
        <string>http://127.0.0.1:3000</string>
        <string>--logfile</string>
        <string>$LOG_FILE</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>$LOG_DIR/tunnel.out.log</string>
    <key>StandardErrorPath</key>
    <string>$LOG_DIR/tunnel.err.log</string>
</dict>
</plist>
EOF

launchctl bootout "gui/$(id -u)" "$PLIST_PATH" 2>/dev/null || true
launchctl bootstrap "gui/$(id -u)" "$PLIST_PATH"
launchctl kickstart -k "gui/$(id -u)/com.flyte.tunnel"

for _ in $(seq 1 20); do
  URL=$(grep -Eo 'https://[a-zA-Z0-9-]+\.trycloudflare\.com' "$LOG_FILE" 2>/dev/null | tail -n 1 || true)
  if [ -n "${URL:-}" ]; then
    echo "TUNNEL_URL=$URL"
    exit 0
  fi
  sleep 1
done

echo "Tunnel started; check $LOG_FILE for URL."
cat "$LOG_FILE" || true
