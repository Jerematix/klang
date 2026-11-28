#!/bin/sh
# Builds the Android APK (phones and TVs) with cargo-apk, then packs it once
# more with android:banner on the application: cargo-apk 0.10 has no field
# for the TV banner, and without it the Android TV launcher shows no tile.
# Needs ANDROID_HOME, ANDROID_NDK_ROOT and, for a release build,
# CARGO_APK_RELEASE_KEYSTORE and CARGO_APK_RELEASE_KEYSTORE_PASSWORD.
set -e
cd "$(dirname "$0")/.."
cargo apk build --release --lib
ROOT=$(pwd)
APK_DIR="$ROOT/target/release/apk"
TOOLS=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
SDK=$(sed -n 's/.*android:targetSdkVersion="\([0-9]*\)".*/\1/p' "$APK_DIR/AndroidManifest.xml")
cd "$APK_DIR"
mkdir -p tv
sed 's|<application |<application android:banner="@drawable/tv_banner" |' AndroidManifest.xml > tv/AndroidManifest.xml
grep -q 'android:banner=' tv/AndroidManifest.xml
"$TOOLS/aapt" package -f -F klang-unaligned.apk -M tv/AndroidManifest.xml \
    -S "$ROOT/assets/android-res" -A "$ROOT/assets/android" \
    -I "$ANDROID_HOME/platforms/android-$SDK/android.jar"
"$TOOLS/aapt" add klang-unaligned.apk lib/*/*.so > /dev/null
"$TOOLS/zipalign" -f 4 klang-unaligned.apk klang.apk
"$TOOLS/apksigner" sign --ks "$CARGO_APK_RELEASE_KEYSTORE" \
    --ks-pass "pass:$CARGO_APK_RELEASE_KEYSTORE_PASSWORD" klang.apk
echo "$APK_DIR/klang.apk"
