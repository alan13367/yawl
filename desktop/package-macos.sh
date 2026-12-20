#!/bin/sh
# Builds Yawl.app and Yawl.dmg in target/. Pass --install to also put the app
# in /Applications.
#
# The app is signed for this Mac only. To give it to others, set
# CODESIGN_IDENTITY to a Developer ID certificate and notarize the disk image.
set -eu
cd "$(dirname "$0")"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=target/Yawl.app
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cargo build --release --locked

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$work/Yawl.iconset"
cp target/release/yawl-desktop "$app/Contents/MacOS/"

sips -s format png icon/yawl.svg --out "$work/icon.png" >/dev/null
for size in 16 32 128 256 512; do
    double=$((size * 2))
    icon="$work/Yawl.iconset/icon_${size}x${size}"
    sips -z $size $size "$work/icon.png" --out "$icon.png" >/dev/null
    sips -z $double $double "$work/icon.png" --out "$icon@2x.png" >/dev/null
done
iconutil -c icns "$work/Yawl.iconset" -o "$app/Contents/Resources/Yawl.icns"

cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>Yawl</string>
  <key>CFBundleExecutable</key><string>yawl-desktop</string>
  <key>CFBundleIconFile</key><string>Yawl</string>
  <key>CFBundleIdentifier</key><string>io.github.alan13367.yawl</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Yawl</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist" >/dev/null

if [ -n "${CODESIGN_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$app"
else
    codesign --force --sign - "$app"
fi

mkdir "$work/image"
cp -R "$app" "$work/image/"
ln -s /Applications "$work/image/Applications"
hdiutil create -quiet -ov -volname Yawl -format ULMO -srcfolder "$work/image" target/Yawl.dmg
echo "Built $PWD/$app and $PWD/target/Yawl.dmg"

if [ "${1:-}" = --install ]; then
    rm -rf /Applications/Yawl.app
    cp -R "$app" /Applications/
    echo "Installed /Applications/Yawl.app"
fi
