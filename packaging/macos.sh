#!/bin/sh
# Packs a program for Apple and Intel processors as HexaVideo.app into dist/.
set -eu
cd "$(dirname "$0")/.."
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf target/package dist; mkdir -p dist
a=target/package/HexaVideo.app/Contents
mkdir -p "$a/MacOS" "$a/Resources"
lipo -create -output "$a/MacOS/hexavideo" \
  target/aarch64-apple-darwin/release/hexavideo target/x86_64-apple-darwin/release/hexavideo
cat assets/fonts/*.txt > "$a/Resources/font-licences.txt"
i=target/package/icon.iconset; mkdir -p "$i"
for n in 16 32 128 256 512; do
  sips -z $n $n web/src/icon-512.png --out "$i/icon_${n}x${n}.png" >/dev/null
done
iconutil -c icns "$i" -o "$a/Resources/icon.icns"
cat > "$a/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>HexaVideo</string>
  <key>CFBundleIdentifier</key><string>app.hexavideo</string>
  <key>CFBundleExecutable</key><string>hexavideo</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$v</string>
  <key>CFBundleVersion</key><string>$v</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.video</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
EOF
# Signed without an identity: Apple's processors refuse unsigned programs.
codesign --force --sign - target/package/HexaVideo.app
ditto -c -k --keepParent target/package/HexaVideo.app "dist/HexaVideo-$v-macos.zip"
