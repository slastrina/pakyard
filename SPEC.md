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
- Asset choice (`assets::rank`): file type for the OS (dmg/pkg/app.zip; msi/exe/msix;
  AppImage/deb/rpm/flatpak; apk), OS words, CPU words; anything for another OS or CPU, and
  checksums/signatures, are dropped. A user regex filter overrides.
- Installing: macOS mounts DMGs (`hdiutil`) and copies the `.app` to `/Applications` (or
  `~/Applications` without admin), opening `.pkg` in Installer. Windows runs MSIs with
  `/passive` and launches EXE/MSIX installers. Linux copies AppImages to `~/Applications`
  with a `.desktop` entry, and installs deb/rpm via apt/dnf/zypper with pkexec. Android
  hands the APK to the system installer through `plugins/apk` and records the package name
  so the installed version is read back from Android.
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
| apt, dnf, pacman, flatpak, snap | Linux | ✓ | | their upgradable lists |
| npm, pnpm | desktop | ✓ | ✓ | `outdated --json` |
| yarn | desktop | | ✓ | npm registry |
| pip | desktop | ✓ | ✓ (venv) | `pip list --outdated` |
| pipx | desktop | ✓ | | PyPI |
| poetry | desktop | | ✓ | `poetry show --outdated` |
| uv | desktop | ✓ (tools) | ✓ | PyPI / `uv pip list --outdated` |
| cargo, gem | desktop | ✓ | | crates.io / `gem outdated` |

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

## Data

`<app data>/pakyard.json`: tracked apps (repo, options, installed version, last release),
project folders, settings. Export strips tokens and cached releases. Import accepts a
Pakyard export, any JSON array of objects with `url`, or one link per line.

## Not yet

- iOS (no sideloading).
- Self-update of Pakyard via the Tauri updater (Homebrew and the release list cover it).
- Non-release sources (direct web pages, F-Droid repos, APKMirror and the like).
