#!/bin/sh
# Builds klang for the iPhone, signs it with the Apple ID in Xcode and installs
# it on the connected iPhone. With a free Apple ID run it again every 7 days.
#   scripts/install-iphone.sh [device-id]   (default: the first connected iPhone)
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export IPHONEOS_DEPLOYMENT_TARGET=16.0
TEAM="${KLANG_TEAM:-$(defaults read com.apple.dt.Xcode IDEProvisioningTeamByIdentifier | grep -m1 teamID | sed 's/.*= //; s/;//')}"
DEVICE="${1:-$(xcrun devicectl list devices 2>/dev/null | awk '/connected/ && /iPhone/ {for (i=1;i<=NF;i++) if ($i ~ /^[0-9A-F]{8}-[0-9A-F]{16}$/) print $i}' | head -1)}"
[ -n "$DEVICE" ] || { echo "no iPhone connected"; exit 1; }
cargo build --release --target aarch64-apple-ios --bin klang
(cd ios && xcodegen generate >/dev/null)
# An incremental build skips signing but still swaps in the new Rust binary,
# which leaves an unsigned app: start from a clean bundle every time.
rm -rf target/ios/xcode/Build/Products/Release-iphoneos/klang.app
xcodebuild -project ios/klang.xcodeproj -scheme klang -configuration Release \
  -destination "id=$DEVICE" -derivedDataPath target/ios/xcode \
  -allowProvisioningUpdates DEVELOPMENT_TEAM="$TEAM" build | tail -1
xcrun devicectl device install app --device "$DEVICE" target/ios/xcode/Build/Products/Release-iphoneos/klang.app
xcrun devicectl device process launch --device "$DEVICE" cloud.laudinger.klang || \
  echo "Installed. First time: iPhone > Settings > General > VPN & Device Management > trust the developer."
