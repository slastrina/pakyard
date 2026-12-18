#!/usr/bin/env bash
# Builds the Mac App Store edition (cargo feature "store"), signs it for the store and uploads
# it to App Store Connect. See STORES.md for the one-time setup.
#
#   ASC_KEY_ID=… ASC_ISSUER_ID=… ASC_KEY_PATH=~/secrets/AuthKey_….p8 ./tools/macos-appstore-release.sh
#   SKIP_UPLOAD=1 ./tools/macos-appstore-release.sh                    # build and sign only
#
# Same environment as the other iokig apps' tools/ios-release.sh (ASC_KEY_ID, ASC_ISSUER_ID,
# ASC_KEY_PATH).
#
# Needs in the login keychain: "3rd Party Mac Developer Application: …" (or "Apple
# Distribution: …") and "3rd Party Mac Developer Installer: …"; and the Mac App Store
# provisioning profile for com.iokig.pakyard saved as src-tauri/appstore.provisionprofile.
set -euo pipefail
cd "$(dirname "$0")/.."

APP_ID="${APP_ID:-$(security find-identity -v -p codesigning | grep -Eo '"(3rd Party Mac Developer Application|Apple Distribution): [^"]+"' | head -1 | tr -d '"')}"
PKG_ID="${PKG_ID:-$(security find-identity -v | grep -Eo '"3rd Party Mac Developer Installer: [^"]+"' | head -1 | tr -d '"')}"
: "${APP_ID:?No 3rd Party Mac Developer Application / Apple Distribution certificate in the keychain}"
: "${PKG_ID:?No 3rd Party Mac Developer Installer certificate in the keychain}"
[ -f src-tauri/appstore.provisionprofile ] || { echo "Save the Mac App Store provisioning profile as src-tauri/appstore.provisionprofile"; exit 1; }

VERSION=$(node -p "require('./src-tauri/tauri.conf.json').version")
APPLE_SIGNING_IDENTITY="$APP_ID" npx tauri build \
  --target universal-apple-darwin --bundles app --features store \
  --config src-tauri/tauri.appstore.conf.json

APP="src-tauri/target/universal-apple-darwin/release/bundle/macos/Pakyard.app"
OUT="src-tauri/target/Pakyard_${VERSION}_appstore.pkg"
productbuild --component "$APP" /Applications --sign "$PKG_ID" "$OUT"
echo "Built $OUT"

[ -n "${SKIP_UPLOAD:-}" ] && exit 0
: "${ASC_KEY_ID:?Set ASC_KEY_ID (App Store Connect API key id)}"
: "${ASC_ISSUER_ID:?Set ASC_ISSUER_ID (App Store Connect issuer id)}"
# altool looks for the key in ~/.appstoreconnect/private_keys.
if [[ -n "${ASC_KEY_PATH:-}" ]]; then
  mkdir -p ~/.appstoreconnect/private_keys
  cp -n "${ASC_KEY_PATH/#\~/$HOME}" ~/.appstoreconnect/private_keys/ 2>/dev/null || true
fi
xcrun altool --upload-app --type macos --file "$OUT" --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID"
