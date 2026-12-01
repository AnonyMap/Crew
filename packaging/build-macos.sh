#!/usr/bin/env bash
# Build Crew.app and Crew-<version>-macos-universal.dmg (Apple silicon + Intel in one app).
# Run on macOS with Xcode command-line tools and rustup.
#
#   packaging/build-macos.sh                 # universal (aarch64 + x86_64)
#   ARCHS=aarch64 packaging/build-macos.sh   # one architecture: aarch64 or x86_64
#
# Signing (optional): with MACOS_SIGN_IDENTITY set (a "Developer ID Application: …" identity in the
# keychain) the app is signed with the hardened runtime; otherwise it's ad-hoc signed, which runs
# after the user allows it (right-click › Open, or System Settings › Privacy & Security).
# Notarization (optional): set APPLE_ID, APPLE_TEAM_ID and APPLE_APP_PASSWORD as well.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
OUT="${OUT:-$ROOT/dist}"
ARCHS="${ARCHS:-aarch64 x86_64}"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-11.0}"

BINS=()
for a in $ARCHS; do
    t="$a-apple-darwin"
    rustup target add "$t" >/dev/null
    cargo build --release --target "$t"
    BINS+=("target/$t/release/crew")
done

WORK="$(mktemp -d)"
APP="$WORK/Crew.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [[ ${#BINS[@]} -gt 1 ]]; then
    lipo -create -output "$APP/Contents/MacOS/crew" "${BINS[@]}"
    SUFFIX=universal
else
    cp "${BINS[0]}" "$APP/Contents/MacOS/crew"
    SUFFIX="${ARCHS// /}"
fi
chmod 755 "$APP/Contents/MacOS/crew"

# Icon: render the PNG sizes macOS wants, then pack them into an .icns.
ICONSET="$WORK/crew.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
    "$APP/Contents/MacOS/crew" render-icon "$ICONSET/icon_${s}x${s}.png" "$s" >/dev/null
    "$APP/Contents/MacOS/crew" render-icon "$ICONSET/icon_${s}x${s}@2x.png" "$((s * 2))" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/crew.icns"

sed "s/@VERSION@/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
    codesign --force --options runtime --timestamp --entitlements packaging/macos/entitlements.plist \
        --sign "$MACOS_SIGN_IDENTITY" "$APP/Contents/MacOS/crew"
    codesign --force --options runtime --timestamp --entitlements packaging/macos/entitlements.plist \
        --sign "$MACOS_SIGN_IDENTITY" "$APP"
else
    codesign --force --deep --sign - "$APP"
fi
codesign --verify --deep --strict "$APP"

mkdir -p "$OUT"
DMG="$OUT/Crew-$VERSION-macos-$SUFFIX.dmg"
STAGE="$WORK/dmg"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
rm -f "$DMG"
hdiutil create -volname "Crew $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null

if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
    codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$DMG"
    if [[ -n "${APPLE_ID:-}" && -n "${APPLE_TEAM_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" ]]; then
        xcrun notarytool submit "$DMG" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_PASSWORD" --wait
        xcrun stapler staple "$DMG"
    fi
fi

# A zipped app too, for people who prefer it to a disk image.
ditto -c -k --keepParent "$APP" "$OUT/Crew-$VERSION-macos-$SUFFIX.zip"
echo "built $DMG"
