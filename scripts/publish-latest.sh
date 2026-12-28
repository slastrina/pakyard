#!/bin/bash
# Finishes a release: adds a copy of each download under a name without the version, then
# marks the release as latest. Links to
#   https://github.com/slastrina/pakyard/releases/latest/download/Pakyard-macos.dmg
# (and the rest below) then always get the newest version: iokig.com uses them.
#
# Run by release.yml once every build is in. By hand: scripts/publish-latest.sh v1.2.3
set -euo pipefail
TAG=${1:?usage: publish-latest.sh vX.Y.Z}
REPO=${GITHUB_REPOSITORY:-slastrina/pakyard}
V=${TAG#v}

# the release's file | its lasting name
FILES="Pakyard_${V}_universal.dmg|Pakyard-macos.dmg
Pakyard_${V}_x64-setup.exe|Pakyard-windows-setup.exe
Pakyard_${V}_x64_en-US.msi|Pakyard-windows.msi
Pakyard_${V}_amd64.AppImage|Pakyard-linux-x86_64.AppImage
Pakyard_${V}_amd64.deb|Pakyard-linux-x86_64.deb
Pakyard-${V}-1.x86_64.rpm|Pakyard-linux-x86_64.rpm
Pakyard_${V}_aarch64.AppImage|Pakyard-linux-arm64.AppImage
Pakyard_${V}_arm64.deb|Pakyard-linux-arm64.deb
Pakyard-${V}-1.aarch64.rpm|Pakyard-linux-arm64.rpm"
# Desktop-only releases while Android is on hold; iokig.com then links to a fixed APK.
[ -f "$(dirname "$0")/android-on-hold" ] || FILES="$FILES
Pakyard_${V}_android.apk|Pakyard-android.apk"

have=$(gh release view "$TAG" -R "$REPO" --json assets -q '.assets[].name')
missing=""
while IFS='|' read -r from _; do
  grep -qxF "$from" <<<"$have" || missing="$missing $from"
done <<<"$FILES"
grep -qxF latest.json <<<"$have" || missing="$missing latest.json"
if [ -n "$missing" ]; then
  echo "$TAG isn't complete, so it isn't marked latest. Missing:$missing" >&2
  exit 1
fi

dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
mkdir "$dir/out"
args=()
while IFS='|' read -r from _; do args+=(--pattern "$from"); done <<<"$FILES"
gh release download "$TAG" -R "$REPO" --dir "$dir" "${args[@]}"
while IFS='|' read -r from to; do mv "$dir/$from" "$dir/out/$to"; done <<<"$FILES"
gh release upload "$TAG" -R "$REPO" --clobber "$dir"/out/*
gh release edit "$TAG" -R "$REPO" --prerelease=false --latest
echo "$TAG is the latest release"
