#!/bin/bash
# Build dist/folder2serato.app (double-clickable macOS app).
# Usage: scripts/bundle-macos.sh [path/to/binary]   (default: builds a release binary)
set -euo pipefail
cd "$(dirname "$0")/.."
BIN="${1:-}"
if [ -z "$BIN" ]; then
  cargo build --release
  BIN=target/release/folder2serato
fi
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
APP=dist/folder2serato.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp "$BIN" "$APP/Contents/MacOS/folder2serato"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>folder2serato</string>
  <key>CFBundleDisplayName</key><string>folder2serato</string>
  <key>CFBundleIdentifier</key><string>local.folder2serato</string>
  <key>CFBundleExecutable</key><string>folder2serato</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppleEventsUsageDescription</key><string>Used to quit Serato DJ before syncing.</string>
</dict></plist>
PLIST
codesign --force --sign - "$APP" >/dev/null 2>&1 || true   # ad-hoc signature
echo "Built $APP"
