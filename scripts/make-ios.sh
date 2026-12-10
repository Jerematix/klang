#!/bin/sh
# Builds klang for the iPhone and wraps it into Klang.app.
#   scripts/make-ios.sh sim      -> target/ios/sim/klang.app (Simulator, ad-hoc signed)
#   scripts/make-ios.sh device   -> target/ios/device/klang.app (needs a signing identity:
#                                   KLANG_IOS_IDENTITY="Apple Development: …" and a
#                                   provisioning profile at KLANG_IOS_PROFILE)
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
# One deployment target for Rust and the C parts (aws-lc), or the link fails.
export IPHONEOS_DEPLOYMENT_TARGET=16.0
KIND="${1:-sim}"
case "$KIND" in
  sim) TARGET=aarch64-apple-ios-sim ;;
  device) TARGET=aarch64-apple-ios ;;
  *) echo "usage: $0 sim|device"; exit 1 ;;
esac
cargo build --release --target "$TARGET" --bin klang
APP="target/ios/$KIND/klang.app"
rm -rf "$APP"
mkdir -p "$APP"
cp "target/$TARGET/release/klang" "$APP/klang"
python3 - "$APP" <<'PY'
import sys
from PIL import Image
app = sys.argv[1]
icon = Image.open("ios/klang/Assets.xcassets/AppIcon.appiconset/icon-1024.png").convert("RGB")
for size, name in [(120, "AppIcon60x60@2x.png"), (180, "AppIcon60x60@3x.png")]:
    icon.resize((size, size), Image.LANCZOS).save(f"{app}/{name}")
PY
cat > "$APP/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>klang</string>
  <key>CFBundleDisplayName</key><string>klang</string>
  <key>CFBundleIdentifier</key><string>cloud.laudinger.klang</string>
  <key>CFBundleExecutable</key><string>klang</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleShortVersionString</key><string>0.3.0</string>
  <key>MinimumOSVersion</key><string>16.0</string>
  <key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
  <key>UIRequiredDeviceCapabilities</key><array><string>arm64</string></array>
  <key>UILaunchScreen</key><dict><key>UIColorName</key><string></string></dict>
  <key>UIApplicationSceneManifest</key><dict>
    <key>UIApplicationSupportsMultipleScenes</key><false/>
    <key>UISceneConfigurations</key><dict>
      <key>UIWindowSceneSessionRoleApplication</key><array><dict>
        <key>UISceneConfigurationName</key><string>Default</string>
      </dict></array>
    </dict>
  </dict>
  <key>UIStatusBarStyle</key><string>UIStatusBarStyleLightContent</string>
  <key>UIBackgroundModes</key><array><string>audio</string></array>
  <key>CFBundleIcons</key><dict><key>CFBundlePrimaryIcon</key><dict>
    <key>CFBundleIconFiles</key><array><string>AppIcon60x60</string></array>
  </dict></dict>
  <key>UISupportedInterfaceOrientations</key><array><string>UIInterfaceOrientationPortrait</string></array>
</dict>
</plist>
PLIST
if [ "$KIND" = sim ]; then
  codesign --force --sign - "$APP"
else
  cp "$KLANG_IOS_PROFILE" "$APP/embedded.mobileprovision"
  codesign --force --sign "$KLANG_IOS_IDENTITY" "$APP"
fi
echo "built $APP"
