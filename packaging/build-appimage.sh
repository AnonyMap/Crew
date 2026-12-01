#!/usr/bin/env bash
# Build Crew-<version>-x86_64.AppImage.
#
#   packaging/build-appimage.sh            # cargo-zigbuild with a glibc 2.31 floor when available
#   GLIBC=2.28 packaging/build-appimage.sh # another floor
#   NATIVE=1 packaging/build-appimage.sh   # plain cargo build (this machine's glibc)
#   APPIMAGETOOL=/path/to/appimagetool     # otherwise looked up on PATH
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
GLIBC="${GLIBC:-2.31}"
OUT="${OUT:-$ROOT/dist}"

if [[ -z "${NATIVE:-}" ]] && command -v cargo-zigbuild >/dev/null; then
    cargo zigbuild --release --target "x86_64-unknown-linux-gnu.$GLIBC"
    BIN="target/x86_64-unknown-linux-gnu/release/crew"
else
    cargo build --release
    BIN="target/release/crew"
fi

APPDIR="$(mktemp -d)/Crew.AppDir"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
install -m755 "$BIN" "$APPDIR/usr/bin/crew"
"$APPDIR/usr/bin/crew" render-icon "$APPDIR/crew.png" 256 >/dev/null
install -m755 packaging/AppRun "$APPDIR/AppRun"
install -m644 packaging/crew.desktop "$APPDIR/crew.desktop"
install -m644 packaging/crew.desktop "$APPDIR/usr/share/applications/crew.desktop"
install -m644 "$APPDIR/crew.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/crew.png"
ln -sf crew.png "$APPDIR/.DirIcon"

TOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
[[ -n "$TOOL" ]] || { echo "appimagetool not found; set APPIMAGETOOL" >&2; exit 1; }
mkdir -p "$OUT"
TARGET="$OUT/Crew-$VERSION-x86_64.AppImage"
# appimagetool is itself an AppImage: extract-and-run works without FUSE (containers, CI).
# APPIMAGE_RUNTIME: a pre-downloaded type2 runtime (otherwise appimagetool fetches it itself).
RUNTIME_ARGS=()
[[ -n "${APPIMAGE_RUNTIME:-}" ]] && RUNTIME_ARGS=(--runtime-file "$APPIMAGE_RUNTIME")
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "${RUNTIME_ARGS[@]}" "$APPDIR" "$TARGET"
echo "built $TARGET"
