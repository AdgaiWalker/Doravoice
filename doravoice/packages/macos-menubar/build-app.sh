#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC="${SCRIPT_DIR}/DoraVoiceMenuBar.swift"
APP_DIR="/Applications/DoraVoice.app"
CONTENTS="${APP_DIR}/Contents"
MACOS_DIR="${CONTENTS}/MacOS"
BIN="${MACOS_DIR}/DoraVoice"
PLIST="${CONTENTS}/Info.plist"

rm -rf "${APP_DIR}"
mkdir -p "${MACOS_DIR}"

echo "Compiling DoraVoiceMenuBar.swift..."
swiftc -O -parse-as-library \
  -framework AppKit \
  -framework AVFoundation \
  -framework ApplicationServices \
  -framework CoreImage \
  -o "${BIN}" \
  "${SRC}"

cat > "${PLIST}" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>DoraVoice</string>
  <key>CFBundleDisplayName</key>
  <string>DoraVoice</string>
  <key>CFBundleIdentifier</key>
  <string>com.doravoice.menubar</string>
  <key>CFBundleVersion</key>
  <string>1.1.0</string>
  <key>CFBundleShortVersionString</key>
  <string>1.1.0</string>
  <key>CFBundleExecutable</key>
  <string>DoraVoice</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>DoraVoice 需要使用麦克风进行实时流式语音识别与原声归档。</string>
  <key>NSAppTransportSecurity</key>
  <dict>
    <key>NSAllowsLocalNetworking</key>
    <true/>
  </dict>
</dict>
</plist>
EOF

codesign --force --deep --sign - "${APP_DIR}"
echo "Built and signed ${APP_DIR}"
ls -lh "${BIN}"
