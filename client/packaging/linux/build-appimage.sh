#!/usr/bin/env bash
# Packs dist/sidequest-mail into dist/SidequestMail-<version>-x86_64.AppImage and a .tar.gz.
# Run build-binary.sh first (it builds against an old glibc so the AppImage runs on old and new distros).
# appimagetool is fetched from its official GitHub releases unless APPIMAGETOOL points at one.
set -euo pipefail
cd "$(dirname "$0")/../.."
ID=io.github.theStyleWithin.SidequestMail
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ARCH=${ARCH:-x86_64}
BIN=${BIN:-dist/sidequest-mail}
OUT=dist
APPDIR=$(mktemp -d)/SidequestMail.AppDir
trap 'rm -rf "$(dirname "$APPDIR")"' EXIT

install -Dm755 "$BIN" "$APPDIR/usr/bin/sidequest-mail"
install -Dm644 packaging/linux/$ID.desktop "$APPDIR/usr/share/applications/$ID.desktop"
install -Dm644 packaging/linux/$ID.desktop "$APPDIR/$ID.desktop"
install -Dm644 packaging/linux/$ID.metainfo.xml "$APPDIR/usr/share/metainfo/$ID.metainfo.xml"
install -Dm644 packaging/assets/sidequest-mail-256.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/$ID.png"
install -Dm644 packaging/assets/sidequest-mail.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/$ID.svg"
install -Dm644 packaging/assets/sidequest-mail-256.png "$APPDIR/$ID.png"
install -Dm644 ../LICENSE "$APPDIR/usr/share/licenses/sidequest-mail/LICENSE"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/sidequest-mail" "$@"
RUN
chmod 755 "$APPDIR/AppRun"

TOOL=${APPIMAGETOOL:-}
if [ -z "$TOOL" ]; then
    TOOL=dist/.appimagetool
    [ -x "$TOOL" ] || { curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage"; chmod +x "$TOOL"; }
fi
APPIMAGE="$OUT/SidequestMail-$VERSION-$ARCH.AppImage"
# --appimage-extract-and-run lets this work where FUSE isn't available (containers, CI).
ARCH=$ARCH "$TOOL" --appimage-extract-and-run ${RUNTIME_FILE:+--runtime-file "$RUNTIME_FILE"} --no-appstream "$APPDIR" "$APPIMAGE"
chmod +x "$APPIMAGE"

# Plain tarball for people who don't want an AppImage.
T=$(mktemp -d)/sidequest-mail-$VERSION-linux-$ARCH
install -Dm755 "$BIN" "$T/sidequest-mail"
install -Dm644 packaging/linux/$ID.desktop "$T/$ID.desktop"
install -Dm644 packaging/linux/$ID.metainfo.xml "$T/$ID.metainfo.xml"
install -Dm644 packaging/assets/sidequest-mail-256.png "$T/$ID.png"
install -Dm644 packaging/assets/sidequest-mail.svg "$T/$ID.svg"
install -Dm644 ../LICENSE "$T/LICENSE"
install -Dm644 packaging/linux/TARBALL-README.txt "$T/README.txt"
tar -C "$(dirname "$T")" -czf "$OUT/sidequest-mail-$VERSION-linux-$ARCH.tar.gz" "$(basename "$T")"
rm -rf "$(dirname "$T")"
(cd "$OUT" && sha256sum SidequestMail-$VERSION-$ARCH.AppImage sidequest-mail-$VERSION-linux-$ARCH.tar.gz > SHA256SUMS-linux)
ls -la "$OUT"
