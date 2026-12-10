#!/bin/sh
# Builds klang and wraps the binary into a double-clickable .app bundle.
set -e
cd "$(dirname "$0")/.."
cargo build --release
APP="${1:-/Applications/klang.app}"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/klang "$APP/Contents/MacOS/klang"
cp assets/icon/klang.icns "$APP/Contents/Resources/klang.icns"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>klang</string>
  <key>CFBundleDisplayName</key><string>klang</string>
  <key>CFBundleIdentifier</key><string>cloud.laudinger.klang</string>
  <key>CFBundleVersion</key><string>0.3.0</string>
  <key>CFBundleShortVersionString</key><string>0.3.0</string>
  <key>CFBundleExecutable</key><string>klang</string>
  <key>CFBundleIconFile</key><string>klang</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
# Finder and the Dock cache icons; touching the bundle makes them look again.
touch "$APP"
echo "built $APP"
