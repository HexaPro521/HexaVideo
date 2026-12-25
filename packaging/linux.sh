#!/bin/sh
# Packs target/release/hexavideo as a .tar.gz and a .deb into dist/.
set -eu
cd "$(dirname "$0")/.."
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
r=target/package
rm -rf "$r" dist; mkdir -p dist
t="$r/HexaVideo-$v"; mkdir -p "$t"
cp target/release/hexavideo packaging/hexavideo.desktop README.md "$t/"
cp web/src/icon.svg "$t/hexavideo.svg"
cat assets/fonts/*.txt > "$t/font-licences.txt"
tar -C "$r" -czf "dist/HexaVideo-$v-linux-$arch.tar.gz" "HexaVideo-$v"

d="$r/deb"
install -Dm755 target/release/hexavideo "$d/usr/bin/hexavideo"
install -Dm644 packaging/hexavideo.desktop "$d/usr/share/applications/hexavideo.desktop"
install -Dm644 "vendor/hexa-ui/mime/hexavideo.xml" "$d/usr/share/mime/packages/hexavideo.xml"
install -Dm644 web/src/icon.svg "$d/usr/share/icons/hicolor/scalable/apps/hexavideo.svg"
install -Dm644 "$t/font-licences.txt" "$d/usr/share/doc/hexavideo/copyright"
mkdir -p "$d/DEBIAN"
cat > "$d/DEBIAN/control" <<EOF
Package: hexavideo
Version: $v
Architecture: $arch
Maintainer: HexaPro521 <224296389+HexaPro521@users.noreply.github.com>
Section: video
Priority: optional
Depends: ffmpeg, libc6 (>= 2.35), libasound2 | libasound2t64, libxkbcommon0, libxkbcommon-x11-0, libx11-xcb1, libxcursor1, libxi6, libxrandr2
Recommends: mesa-vulkan-drivers, xdg-desktop-portal, zenity, xdg-utils
Description: Video editor
 Edits videos on a timeline with titles, effects, transitions and sound.
EOF
dpkg-deb --root-owner-group --build "$d" "dist/HexaVideo-$v-linux-$arch.deb"
