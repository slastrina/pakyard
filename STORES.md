# Store editions

Pakyard ships in two editions from the same code:

| | Full (GitHub releases, Homebrew) | Store (Mac App Store, Google Play) |
|---|---|---|
| Build | default | `--features store` (+ `PAKYARD_STORE=1` for Android) |
| Track releases, notify | ✓ | ✓ |
| Install apps it downloads | ✓ | opens the download; "I've installed it" records the version |
| Package managers, system updates | ✓ | — (sandboxed apps can't run other programs) |
| Self-update | Tauri updater / brew | the store |
| Start at login (macOS) | LaunchAgent | — for now (needs SMAppService) |

Why: Mac App Store apps run in the App Sandbox (no running `brew`, `npm`, `softwareupdate`)
and guideline 2.4.5 forbids apps that download and install other software. Google Play's
Device and Network Abuse policy forbids installing apps from outside Play, and
`REQUEST_INSTALL_PACKAGES` / `QUERY_ALL_PACKAGES` are restricted permissions. The store
edition stays inside those rules: it is a release tracker and notifier.

## Mac App Store

One-time setup (developer.apple.com, team LN23P43535). **Done 18 Dec 2026:** bundle ID
registered, App Store Connect app 6849095184 created, both certificates in the login keychain,
profile "Pakyard Mac App Store" (expires 18 Dec 2027) saved as
`src-tauri/appstore.provisionprofile`. Renew the profile through the API or the portal before
it expires.

1. **Identifiers:** App ID `com.iokig.pakyard` (explicit). No extra capabilities.
2. **Certificates:** "Apple Distribution" (or "3rd Party Mac Developer Application") and
   "3rd Party Mac Developer Installer", installed in the login keychain. The keychain
   currently has only Developer ID Application and Apple Development.
3. **Profile:** a Mac App Store distribution provisioning profile for `com.iokig.pakyard`,
   saved as `src-tauri/appstore.provisionprofile` (git-ignored).
4. **App Store Connect:** new macOS app, bundle ID `com.iokig.pakyard`, SKU `pakyard`,
   category Utilities / Developer Tools. Privacy: Data Not Collected. Privacy policy URL:
   https://iokig.com/pakyard/privacy. Support URL: https://iokig.com/support.

Each release:

```sh
ASC_KEY_ID=… ASC_ISSUER_ID=… ASC_KEY_PATH=~/secrets/AuthKey_….p8 ./tools/macos-appstore-release.sh
```

builds the universal store edition with `src-tauri/tauri.appstore.conf.json` (sandbox
entitlements in `src-tauri/AppStore.entitlements`), wraps it in a signed `.pkg` and uploads it
with `altool`. Then submit the build in App Store Connect.

Review notes to paste: "Pakyard tracks new releases of open-source apps on GitHub, GitLab and
Codeberg and notifies the user. It does not download or install software itself; the
Download button opens the release file in the user's browser."

## Google Play

**Not planned (decided 25 December 2026).** Clause 4.5 of Google's developer agreement bars
products that help distribute Android apps outside Play, so even the store edition would be a
risk to the account. The APK stays on GitHub releases. The notes below are kept for reference.

One-time setup:

1. **Play Console:** new app, package `com.iokig.pakyard`, free, category Tools.
2. **Upload key:** create a keystore (`keytool -genkeypair -v -keystore pakyard-upload.jks
   -alias pakyard -keyalg RSA -keysize 4096 -validity 10000`), keep it out of git, and enrol
   in Play App Signing. CI uses `ANDROID_KEYSTORE_B64` etc. (see release.yml).
3. **Policy forms:** Data safety: no data collected or shared (release lookups go straight
   from the device to GitHub/GitLab/Codeberg). Ads: none. Target audience: 18+ / not
   children. Notifications permission: used to announce new releases.
   The Play edition's manifest (`gen/android/app/src/store/AndroidManifest.xml`) removes
   `REQUEST_INSTALL_PACKAGES` and `QUERY_ALL_PACKAGES`, so no declaration forms for them.
4. **Store listing:** short description "Know when your favourite open-source apps update.",
   phone, 7" and 10" screenshots (the Pixel and tablet emulators), feature graphic 1024×500.

Each release:

```sh
PY_UPLOAD_STORE_FILE=~/secrets/upload.keystore PY_UPLOAD_STORE_PASSWORD_FILE=~/secrets/pw.txt \
PLAY_KEY=~/secrets/iokig-play-….json ./tools/android-release.sh
```

builds the signed store-edition `.aab` and uploads it to the internal track (the same
`tools/android-release.sh` + `tools/play_upload.py` as the other iokig apps; the service
account works for every app in the account). Promote from internal in Play Console.

## Versioning

Bump `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json` together. Android's
`versionCode` comes from the version (Tauri derives it); never reuse one for an upload.
