#!/usr/bin/env bash
# Builds the signed Google Play bundle (.aab) of the store edition and, if a Play
# service-account key is given, uploads it to a Play track. Same shape as the other iokig
# apps' tools/android-release.sh. Nothing secret is stored in the repo: every credential
# comes from the environment.
#
#   PY_UPLOAD_STORE_FILE      Path to the upload keystore (the same one as your other apps is fine)
#   PY_UPLOAD_STORE_PASSWORD  Keystore password
#   PY_UPLOAD_STORE_PASSWORD_FILE  Or: a file holding the keystore password
#   PY_UPLOAD_KEY_ALIAS       Optional: key alias (defaults to the keystore's only key)
#   PY_UPLOAD_KEY_PASSWORD    Optional: key password (defaults to the keystore password)
#   PLAY_KEY                  Optional: path to the Play service-account JSON; uploads when set
#   PLAY_TRACK                Optional: internal (default), alpha, beta or production
#   PLAY_NOTES                Optional: release notes
#   EDITION                   Optional: "store" (default, for Play) or "full" (sideload APK build)
#
# Example:
#   PY_UPLOAD_STORE_FILE=~/secrets/upload.keystore PY_UPLOAD_STORE_PASSWORD_FILE=~/secrets/pw.txt \
#   PLAY_KEY=~/secrets/iokig-play.json ./tools/android-release.sh
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ -z "${PY_UPLOAD_STORE_PASSWORD:-}" && -n "${PY_UPLOAD_STORE_PASSWORD_FILE:-}" ]]; then
  PY_UPLOAD_STORE_PASSWORD="$(tr -d '\r\n' < "${PY_UPLOAD_STORE_PASSWORD_FILE/#\~/$HOME}")"
fi
for v in PY_UPLOAD_STORE_FILE PY_UPLOAD_STORE_PASSWORD; do
  [[ -n "${!v:-}" ]] || { echo "Set $v (see the top of this script)" >&2; exit 1; }
done
PY_UPLOAD_STORE_FILE="${PY_UPLOAD_STORE_FILE/#\~/$HOME}"
[[ -f "$PY_UPLOAD_STORE_FILE" ]] || { echo "Keystore not found: $PY_UPLOAD_STORE_FILE" >&2; exit 1; }
export PY_UPLOAD_STORE_PASSWORD
PY_UPLOAD_KEY_PASSWORD="${PY_UPLOAD_KEY_PASSWORD:-$PY_UPLOAD_STORE_PASSWORD}"
if [[ -z "${PY_UPLOAD_KEY_ALIAS:-}" ]]; then
  PY_UPLOAD_KEY_ALIAS="$(keytool -list -keystore "$PY_UPLOAD_STORE_FILE" -storepass:env PY_UPLOAD_STORE_PASSWORD 2>/dev/null \
    | awk -F, '/PrivateKeyEntry/ {print $1; exit}')"
  [[ -n "$PY_UPLOAD_KEY_ALIAS" ]] || { echo "Couldn't read a key alias; set PY_UPLOAD_KEY_ALIAS" >&2; exit 1; }
fi

# The Gradle build (src-tauri/gen/android/app/build.gradle.kts) signs with these.
export PAKYARD_KEYSTORE_PATH="$PY_UPLOAD_STORE_FILE"
export PAKYARD_KEYSTORE_PASSWORD="$PY_UPLOAD_STORE_PASSWORD"
export PAKYARD_KEY_ALIAS="$PY_UPLOAD_KEY_ALIAS"
export PAKYARD_KEY_PASSWORD="$PY_UPLOAD_KEY_PASSWORD"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
export NDK_HOME="${NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}"
export JAVA_HOME="${JAVA_HOME:-/opt/homebrew/opt/openjdk@17}"

FEATURES=()
if [[ "${EDITION:-store}" == "store" ]]; then
  export PAKYARD_STORE=1
  FEATURES=(--features store)
fi
npx tauri android build --aab "${FEATURES[@]}"
AAB=src-tauri/gen/android/app/build/outputs/bundle/universalRelease/app-universal-release.aab
jarsigner -verify "$AAB" >/dev/null || { echo "The bundle isn't signed; check the PY_UPLOAD_* values" >&2; exit 1; }
echo "Signed bundle: $AAB"

if [[ -n "${PLAY_KEY:-}" ]]; then
  PLAY_KEY="${PLAY_KEY/#\~/$HOME}"
  python3 tools/play_upload.py --key "$PLAY_KEY" --package com.iokig.pakyard \
    --aab "$AAB" --track "${PLAY_TRACK:-internal}" ${PLAY_NOTES:+--notes "$PLAY_NOTES"}
else
  echo "PLAY_KEY not set, so nothing was uploaded. Upload $AAB in Play Console, or rerun with PLAY_KEY."
fi
