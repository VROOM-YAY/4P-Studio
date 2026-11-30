#!/bin/sh
# Builds "4P Studio.app" (one universal binary for Apple Silicon and Intel) and packs it into
# dist/4P-Studio-<version>-macos.dmg, with an Applications shortcut to drag it onto.
# Run on a Mac from the project folder:  sh packaging/macos/make-dmg.sh
set -eu
cd "$(dirname "$0")/../.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/daw-app/Cargo.toml | head -1)
APP="target/macos/4P Studio.app"
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-stable}"   # rust-toolchain.toml pins the Windows toolchain

for t in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$t" >/dev/null
    cargo build --release -p daw-app --target "$t"
done

rm -rf target/macos && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/fourp-studio" \
    target/aarch64-apple-darwin/release/fourp-studio target/x86_64-apple-darwin/release/fourp-studio
sed "s/__VERSION__/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"

# App icon from the 512 px artwork.
ICONSET=target/macos/icon.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256; do
    sips -z $s $s assets/icon-source.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
    sips -z $((s * 2)) $((s * 2)) assets/icon-source.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
cp assets/icon-source.png "$ICONSET/icon_512x512.png"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/icon.icns"

# Not signed with an Apple Developer ID: an ad-hoc signature lets Apple Silicon run it.
codesign --force --deep --sign - "$APP"

STAGE=target/macos/dmg
mkdir -p "$STAGE" dist
cp -R "$APP" "$STAGE/"
ln -sf /Applications "$STAGE/Applications"
DMG="dist/4P-Studio-$VERSION-macos.dmg"
# hdiutil sometimes fails with "Resource busy" on CI runners (Spotlight/indexer still holding
# the staged app). Detach any leftover volume, flush, and retry a few times.
sync
built=0
for attempt in 1 2 3 4 5; do
    hdiutil detach "/Volumes/4P Studio" >/dev/null 2>&1 || true
    rm -f "$DMG"
    if hdiutil create -volname "4P Studio" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null 2>&1; then
        built=1
        break
    fi
    echo "hdiutil create failed (attempt $attempt), retrying in 5s..." >&2
    sleep 5
done
if [ "$built" -ne 1 ]; then
    hdiutil create -volname "4P Studio" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
fi
echo "Built $DMG ($(du -h "$DMG" | cut -f1))"
