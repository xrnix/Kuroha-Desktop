#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-0.8.0}"
ARCH="${2:-arm64}"
STAGE_DIR="dist/macos-stage"
APP_BUNDLE="${STAGE_DIR}/Kuroha.app"
DMG_OUT="dist/Kuroha-${VERSION}-macos-${ARCH}.dmg"

rm -rf "${STAGE_DIR}" "${DMG_OUT}"
mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"

cp target/release/kuroha-reader "${APP_BUNDLE}/Contents/MacOS/kuroha-reader"
chmod +x "${APP_BUNDLE}/Contents/MacOS/kuroha-reader"

cp -a dist/host "${APP_BUNDLE}/Contents/host"
chmod +x "${APP_BUNDLE}/Contents/host/bin/kuroha-bridge"

sed "s/__VERSION__/${VERSION}/g" packaging/macos/Info.plist > "${APP_BUNDLE}/Contents/Info.plist"

# Build .icns from 512px PNG using sips + iconutil
ICONSET="${STAGE_DIR}/kuroha.iconset"
mkdir -p "${ICONSET}"
PNG="packaging/icons/kuroha.xrnix.app.png"
for sz in 16 32 128 256 512; do
  sips -z "${sz}" "${sz}" "${PNG}" --out "${ICONSET}/icon_${sz}x${sz}.png" >/dev/null
  sz2=$((sz * 2))
  if [ "${sz2}" -le 512 ]; then
    sips -z "${sz2}" "${sz2}" "${PNG}" --out "${ICONSET}/icon_${sz}x${sz}@2x.png" >/dev/null
  fi
done
iconutil -c icns "${ICONSET}" -o "${APP_BUNDLE}/Contents/Resources/kuroha.icns"
rm -rf "${ICONSET}"

# Ad-hoc sign so Gatekeeper does not report a damaged bundle
codesign --force --deep --sign - "${APP_BUNDLE}" || true

ln -s /Applications "${STAGE_DIR}/Applications"
hdiutil create -volname "Kuroha ${VERSION}" -srcfolder "${STAGE_DIR}" -ov -format UDZO "${DMG_OUT}"
echo "Created ${DMG_OUT}"
