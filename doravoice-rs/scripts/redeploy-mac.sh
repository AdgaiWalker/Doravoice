#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
APP="/Applications/DoraVoice.app"
PLIST="$HOME/Library/LaunchAgents/com.doravoice.desktop.plist"
SIGN_ID="${DORAVOICE_SIGN_ID:-Developer ID Application: cong ni (26GG8J688T)}"
UID_NUM="$(id -u)"

cd "$REPO_DIR"
(cd "$REPO_DIR/apps/web-ui" && bun run build)
cargo build -p doravoice-desktop

launchctl bootout "gui/$UID_NUM" "$PLIST" 2>/dev/null || true
pkill -f "$APP/Contents/MacOS/doravoice" 2>/dev/null || true
sleep 1

mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$HOME/.doravoice/logs"
cp "$REPO_DIR/target/debug/doravoice" "$APP/Contents/MacOS/doravoice"
chmod 755 "$APP/Contents/MacOS/doravoice"
rm -rf "$APP/Contents/Resources/web-dist"
cp -R "$REPO_DIR/apps/web-ui/dist" "$APP/Contents/Resources/web-dist"

codesign --force --deep --sign "$SIGN_ID" "$APP"
codesign --verify --deep --strict "$APP"
codesign -d -r - "$APP"

: > "$HOME/.doravoice/logs/desktop-rs.stderr.log"
launchctl bootstrap "gui/$UID_NUM" "$PLIST"
sleep 3
cat "$HOME/.doravoice/logs/desktop-rs.stderr.log"
