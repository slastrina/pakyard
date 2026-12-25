# Pakyard

iokig app (`com.iokig.pakyard`): release-asset app installer + GUI for package managers.
Tauri 2, Rust backend in `src-tauri/src`, plain JS/CSS window in `src/`, Android APK plugin
in `plugins/apk`. Read SPEC.md first.

- `cd src-tauri && cargo test` covers parsers (asset ranking, versions, every manager's output).
- `npm run dev` runs the app; `npm run android:build` builds the APK (JAVA_HOME=openjdk@17,
  NDK_HOME=~/Library/Android/sdk/ndk/27.1.12297006).
- Adding a package manager: new `Manager` impl in `managers/`, register in `managers::all()`,
  add a glyph colour in `src/app.js` (`GLYPHS`), and a parser test with real output.
- `pls` CLI: `src-tauri/src/cli.rs` (commands), `shortcuts.rs` (`pls run`), entry in `main.rs`.
  Try it with `ln -s src-tauri/target/debug/pakyard /tmp/pls && /tmp/pls help`.
- Window text is written in English in `src/`; add translations for new strings to every file in
  `src/i18n/` and run `node scripts/check-i18n.mjs`.
- Discover lists: `catalog/` (README there); run `python3 catalog/check.py --online` after
  editing, and add new list files to `BUNDLED` in `catalog.rs`.
- Never name other apps in the same space in code or docs.
- Releases: tag `vX.Y.Z` (bump `package.json`, `src-tauri/Cargo.toml`, `tauri.conf.json`).
  The Homebrew cask lives in slastrina/homebrew-tap and syncs from the release DMG.
