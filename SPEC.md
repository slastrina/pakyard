# Pakyard spec

## Purpose

One place to keep a machine's software current: apps distributed as release assets on
code-hosting sites, and packages owned by the OS and language package managers. Runs on
macOS, Windows, Linux and Android (Tauri 2), identifier `com.iokig.pakyard`.

## Sources

### Apps from releases (`src-tauri/src/sources.rs`, `assets.rs`, `install.rs`)

- Input: any repository link, `owner/repo` (GitHub), git remotes, or release-page links.
- Hosts: GitHub (`api.github.com`), GitLab (`/api/v4`, gitlab.com or any host containing
  "gitlab"), and Forgejo/Gitea for every other host (`/api/v1`).
- The newest release is the highest version (tags are parsed by `version.rs`), excluding
  pre-releases unless the app opts in. Drafts are ignored.
- When it has no download for this device, the newest one that has is offered instead, and the
  window, `pls` and agents name the newer one (`offered` in `lib.rs`). Track-only apps follow the
  newest release whatever it holds. On Android, Pakyard's own update check works the same way.
- Asset choice (`assets::rank`): file type for the OS (dmg/pkg/app.zip; msi/exe/msix;
  AppImage/deb/rpm/flatpak; apk), OS words, CPU words; anything for another OS or CPU, and
  checksums/signatures, are dropped. A user regex filter overrides.
- Installing: macOS mounts DMGs (`hdiutil`) and copies the `.app` to `/Applications` (or
  `~/Applications` without admin), opening `.pkg` in Installer. Windows runs MSIs with
  `/passive` and launches EXE/MSIX installers. Linux copies AppImages to `~/Applications`
  with a `.desktop` entry, and installs deb/rpm via apt/dnf/zypper with pkexec. Android
  hands the APK to the system installer through `plugins/apk` and records the package name
  so the installed version is read back from Android.
- Safety: a published SHA-256 (GitHub's digest, or a checksum file in the release) must match.
  macOS stages the new bundle next to the old, requires the same signing team as the installed
  copy, then swaps; the old one moves to `<app data>/previous/` for `app_go_back`.
  Any release can be picked from the details (`app_versions`). Android refuses a lower
  versionCode, so the older APK is downloaded, the newer app uninstalled (Android asks), then
  the older one installed.
- Per app: `hold`, `skipVersion`, `autoUpdate` (background loop, never while it's running).
- Installed version: what Pakyard installed, what the user entered, or (Android) what the OS
  reports.

### Package managers (`src-tauri/src/managers/`)

Each manager implements `list`, `outdated`, `search`, and builds `install`, `uninstall`,
`upgrade` (one or all) and optionally `refresh` commands. Reads are captured; changes are
streamed to the window as `task` events. Project scope = a folder; the manager runs there
(npm/pnpm/Yarn/Poetry/uv) or with the folder's virtualenv Python (pip).

| id | OS | global | project | outdated from |
|---|---|---|---|---|
| brew | macOS, Linux | ✓ | | `brew outdated --json=v2` |
| mas | macOS | ✓ | | `mas outdated` |
| winget, choco, scoop | Windows | ✓ | | their upgrade/outdated/status output |
| apt, dnf, zypper, pacman, flatpak, snap | Linux | ✓ | | their upgradable lists |
| npm, pnpm | desktop | ✓ | ✓ | `outdated --json` |
| yarn | desktop | | ✓ | npm registry |
| pip | desktop | ✓ | ✓ (venv) | `pip list --outdated` |
| pipx | desktop | ✓ | | PyPI |
| poetry | desktop | | ✓ | `poetry show --outdated` |
| uv | desktop | ✓ (tools) | ✓ | PyPI / `uv pip list --outdated` |
| cargo, gem | desktop | ✓ | | crates.io / `gem outdated` |

System managers (`system.rs`): softwareupdate, windowsupdate, msstore, fwupd, and `ubuntu`
(`do-release-upgrade -c`), which "update everything" always leaves out (`on_its_own`).

- **Holds**: `settings.held` (manager, id, dir, version). With anything held, "update all"
  becomes one update at a time.
- **Security** (`security.rs`, off by default): osv.dev `querybatch` for the installed and
  newest versions; an update's fixes are the advisories only the installed one has, counted
  once across aliases. `MAL-` advisories on the newest version hold it.
- **History** (`history.rs`): `history.jsonl`, by "window", "pls", "agent" or "auto".
- **Setup** (`setup.rs`): an export plus `packages` (each manager's `chosen()`, without
  dependencies), `packageSources` (only brew, flatpak and scoop: others can carry passwords)
  and shortcuts. `plan` compares it with this computer; the window or `pls setup` queues it.
- **Clean up** (`cleanup.rs`): scanning only looks (dry runs and folder sizes). Cleaning runs
  the manager's own command, or empties Pakyard's own folders and Cargo's download cache.

Elevation: Linux system managers run through `pkexec`; Chocolatey runs through a UAC
prompt (`Start-Process -Verb RunAs`).

PATH: GUI apps don't inherit the terminal's PATH, so on macOS/Linux Pakyard asks the login
shell for `$PATH` once (4 s timeout) and adds the usual install locations.

## Window (`src/`)

- Left **sources pane**: Updates (everything), Apps from releases, detected package
  managers with outdated counts, Projects (folder → managers), managers not installed, and
  Settings. Becomes a drawer under 760 px (Android).
- **Updates**: tracked apps with a newer release plus every manager's and project's outdated
  packages, each section with Update all.
- **Manager**: Installed (filter, hide dependencies), Updates, Search/Add.
- **Activity drawer**: every running and finished command with its output.
- **History** and **Clean up** pages. `i18n.js` translates text as it's added to the page
  (English is the key, `src/i18n/`); `a11y.js` names controls and keeps the focus across
  redraws. Both run from one MutationObserver in `app.js`.
- Settings: check interval, notifications, GitHub/GitLab tokens, which managers show,
  theme, import/export.

## Agents (`src-tauri/src/agents/`)

- `pakyard --mcp`: JSON-RPC 2.0 MCP server on stdio, no window. Tools: list_updates,
  list_apps, check_releases, track_app, list_package_managers, search_packages,
  install_package, update_packages. `track_app` writes `inbox.json` in the data folder; the
  window merges it (on Check now and every few minutes) so the two never overwrite saves.
- Settings → Agents: `harness.rs` and `jsonc.rs` are shared with Rattleboard. They find each
  agent app's config, preview the exact edit, back the file up, and add or remove the
  `pakyard` MCP entry and `skills/pakyard/SKILL.md`. Release builds refresh installed skills at
  launch.

## Command line: pls (`src-tauri/src/cli.rs`, `shortcuts.rs`)

- `pakyard pls <args>` (what the launcher runs) or the binary invoked as `pls` runs the CLI
  without the window. Windows attaches to the parent console (the release exe is a GUI app).
- Settings → Command line writes a launcher script (`pls`, or `pls.cmd` on Windows) into the
  first writable PATH folder of /opt/homebrew/bin, /usr/local/bin, ~/.local/bin, ~/bin
  (Windows: %LOCALAPPDATA%\Pakyard\bin, added to the user PATH). It refuses a name another
  program already answers to. Release builds repoint the launcher at launch if Pakyard moved.
- Package commands search managers in parallel, skipping ones that share a registry (pnpm
  and Yarn with npm; uv, pipx and Poetry with pip). Exact matches only; several → numbered
  prompt (or the first with `-y` / no TTY). Changes run with the terminal attached (sudo for
  elevation on macOS/Linux, UAC on Windows); exit status decides success.
- Release installs reuse `install.rs` through `exec::Out::Terminal`, then write `inbox.json`
  (new app, installed version, or removal), which the window merges.
- `--<manager>` is shorthand for `--with`; `--cask` / `--formula` keep one kind of Homebrew
  package (search runs `brew search --formula` and `--cask` separately, since piped output
  has no headings); `--dev` installs a dev dependency in the current folder.
- Sources (`managers/sources.rs`): list, add and remove each manager's taps, repositories,
  remotes, buckets, registries or indexes. `pls source add` guesses the manager from the
  shape (`ppa:` → APT, `copr:` / `.repo` → dnf, `@scope` → npm, `user/repo` → Homebrew,
  `.flatpakrepo` / flathub → Flatpak); the window shows the same as a tab per manager.
  pacman's are listed but changed by editing /etc/pacman.conf.
- Pakyard's own version: `pls version` asks GitHub; `outdated` / `update` include Pakyard
  (`update` does it last: `brew upgrade --cask pakyard`, or the release asset through
  install.rs without tracking it). Other commands print a one-line notice from
  `pls-version.json` or the window's last check, fetching at most once a day, in parallel
  with the command and waiting at most 1.5 s after it.
- macOS ⌘Q hides Pakyard to the menu bar while the tray is on; "Quit Pakyard" in the tray
  menu (or logging out) quits.
- `pls run`: shortcut → tracked app's installed path → program on PATH → macOS app by name.
  Shortcuts (`shortcuts.json`) are an app, a file/script, or a command line run with
  `$SHELL -lc '<command> "$@"'` (Windows `cmd /C`), optionally in a fixed folder.

## Discover, the Launcher and the popover

- `catalog/` holds the lists (`index.json` → `lists/*.json`, format in catalog/README.md);
  `catalog/check.py --online` verifies every source, and CI runs it on pull requests.
  `catalog.rs` fetches them (official from GitHub raw, plus owner/repo, https links or local
  folders; an exported app list becomes a list too, and one picked as a file is copied to
  `<data>/lists/`), caches each in `<data>/catalogs/` for a day, falls back to the copy bundled at build
  time, drops unsafe entries, and resolves each app for this OS: platforms from its sources,
  routes ranked native manager → release → others (a tap's cask after the release), with
  `available` saying whether the manager is installed.
- `catalog_status` works out what's installed: tracked releases, each referenced manager's
  list, and (`launch.rs`) app bundles / Start menu shortcuts / .desktop entries by name.
- Launcher items (settings.launcher) are a Discover app, a path, or a command (terminal or
  background); `launcher_open` opens them for the window, the popover, the tray and `pls run`.
- The popover (`popover.rs`, `src/popover.*`): a transparent always-on-top window under the
  tray icon (vibrancy on macOS), sized to its content; left click toggles it, right click
  shows the menu. Grid or list of launcher apps with `menu` on, when `tray_apps` is on.
- Welcome (`showWelcome`): shown while settings.welcome < WELCOME, for new and upgrading users.
  The last screen offers iokig's other apps that run on this system, with tick boxes; people who
  did the setup before see only the screens they haven't had, once.
- macOS permissions (`permissions.rs`; welcome and Settings → Permissions): Finder automation, which
  can be looked up and asked for, and App Management, which can only be opened in System Settings.
  App Store apps are removed through Finder: `mas uninstall` is refused even as root.
- Missing package managers can be installed with one that exists (`BOOTSTRAP` in app.js).

## Rattleboard notifications (`rattleboard.rs`)

- settings.notifyTo: desktop / rattleboard / both; settings.rattleboard: mode off / local /
  network, url, name, key (stripped from exports). Every notification goes through `notify()`.
- Local: `rattleboard --notify <text> --color orange --seconds 30 --source Pakyard` (no key),
  or the API with this computer's pair link; skipped (desktop instead) when the app's API
  server doesn't answer on its port from Rattleboard's settings.json. Network: the pair link's
  key on POST /rattleboard/notify.

## Data

`<app data>/pakyard.json`: tracked apps (repo, options, installed version, last release),
project folders, settings. Export strips tokens and cached releases. Import accepts a
Pakyard export, any JSON array of objects with `url`, or one link per line.
`shortcuts.json` (pls run), `pls.json` (where the launcher is) and `inbox.json` sit beside it.

## Not yet

- iOS (no sideloading).
- Self-update of Pakyard via the Tauri updater (Homebrew and the release list cover it).
