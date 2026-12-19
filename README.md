<p align="center"><img src="assets/brand/pakyard-wordmark.svg" width="360" alt="Pakyard"></p>

<p align="center"><b>Every app and package on your machine, kept current from one window.</b><br>
An app updater and package manager GUI for macOS, Windows, Linux and Android.</p>

<p align="center"><img src="docs/media/updates-dark.webp" width="900" alt="Pakyard's Updates page: tracked apps with new releases, four macOS updates and Homebrew's outdated packages, with the sources pane on the left"></p>

---

Pakyard installs apps straight from their **GitHub, GitLab and Codeberg releases**. It
picks the download that fits your OS and CPU, installs it the native way, and tells you when
a new version is out. It also puts a friendly face on the **package managers you already
use**, system-wide or inside a project folder.

| Where | What Pakyard manages |
|---|---|
| **Releases** (every platform) | Any GitHub, GitLab (including self-hosted) or Forgejo/Gitea repository (Codeberg and others): `.dmg`, `.pkg`, `.app.zip`, `.msi`, `.exe`, `.msix`, `.AppImage`, `.deb`, `.rpm`, `.flatpak`, `.apk` |
| **macOS** | Homebrew formulae and casks, Mac App Store (via `mas`) |
| **Windows** | winget, Chocolatey, Scoop |
| **Linux** | APT, DNF, pacman, Flatpak, Snap, Homebrew on Linux |
| **Languages, globally** | npm, pnpm, pip, pipx, uv tools, Cargo, RubyGems |
| **Languages, per project** | npm, pnpm, Yarn, pip (virtualenvs), Poetry, uv |

## Features

- **One Updates page** for everything: new app releases next to outdated Homebrew casks,
  winget packages, npm globals and your projects' dependencies, each with **Update** and
  **Update all**.
- **Sources pane**: apps from releases, every package manager Pakyard finds, and your
  project folders, each with a count of what's out of date.
- **Smart downloads**: scores each release asset by file type, OS and CPU words in its name
  (arm64, x86_64, universal, armeabi-v7a, …) and skips checksums and signatures. A
  per-app regex filter covers the odd naming scheme.
- **Native installs**: mounts a DMG and copies the app to Applications, runs MSI installers
  quietly, puts AppImages in `~/Applications` with a menu entry, installs `.deb`/`.rpm`
  through your package manager (with a pkexec prompt), and hands APKs to Android's
  installer.
- **Projects**: add a folder and Pakyard spots `package.json`, `pnpm-lock.yaml`,
  `yarn.lock`, `pyproject.toml` (Poetry or uv), `requirements.txt` or a `.venv`, then lists
  installed packages, outdated ones, and lets you add, remove and upgrade in place.
- **Live activity drawer** streams each command's output as it runs.
- **Background checks** and notifications when a tracked app has a new release.
- **Import and export** your list (JSON, or one repository link per line).
- **System updates** next to everything else: macOS Software Update, Windows Update,
  Microsoft Store apps and Linux firmware (fwupd).
- **Menu bar / system tray** icon with the update count, **start at login**, background
  checks on your schedule with **notifications** (on Android too, while Pakyard is closed).
- **Foldables and dual screens**: the sources pane sits either side of a fold's hinge, and
  dual-screen handhelds such as the AYN Thor show the update list on the second screen.
- **Agents (MCP)**: Settings → Agents connects Claude Code, Claude Desktop, Cursor, Codex,
  Gemini CLI, opencode and VS Code to Pakyard's MCP server (`pakyard --mcp`) and adds a
  Pakyard skill, after showing the exact config edits. Agents can list what's out of date,
  track apps, search, install and update packages, and only change things when you ask.
- **Track only**: follow an app's releases and get notified without Pakyard installing it.
- **Updates itself** from GitHub releases (signed), or with `brew upgrade` for Homebrew installs.
- **Private by design**: no account, no telemetry. Tokens stay on the device; without one,
  Pakyard borrows your GitHub CLI login to avoid GitHub's anonymous rate limit.

| | |
|---|---|
| <img src="docs/media/apps-dark.webp" alt="Apps from releases: LocalSend, OBS Studio, VSCodium, KeePassXC, Joplin and Forgejo with installed and newest versions"> | <img src="docs/media/system-dark.webp" alt="macOS updates: Command Line Tools, macOS 27.3, macOS Tahoe 26.7.4 and Safari with sizes and restart notes"> |
| **Apps from releases.** Paste a link; Pakyard picks the right download. | **System updates.** macOS Software Update, Windows Update, Microsoft Store, Linux firmware. |
| <img src="docs/media/settings-dark.webp" alt="Settings: background checks, notifications, start at login, menu bar icon, updates and Ko-fi"> | |
| **Runs in the background.** Menu bar / tray count, notifications, start at login. | |

## Install

- **macOS:** `brew tap slastrina/tap`, `brew trust --tap slastrina/tap`, then
  `brew install --cask pakyard`. Or download the `.dmg` from
  [Releases](https://github.com/slastrina/pakyard/releases/latest).
- **Windows, Linux and Android:** installers and the APK are on
  [Releases](https://github.com/slastrina/pakyard/releases/latest).

## Using it

1. **Apps from releases** → paste a link such as `github.com/owner/app`, `owner/app`,
   `gitlab.com/group/app` or `codeberg.org/owner/app` → **Look up**. Pakyard shows the
   newest version and the file it would install. **Track**, or **Track and install**.
2. Already have the app? Enter the version you have so Pakyard only flags newer ones.
3. **Package managers** appear in the sources pane when Pakyard finds them on your PATH
   (it reads your login shell's PATH, so Homebrew, nvm, pyenv and cargo installs are found
   even when Pakyard is opened from the Dock).
4. **Projects → +** to add a folder. Multi-tool folders (say, a web app with a Python
   backend) get one entry per tool.
5. **Settings → Access tokens**: a read-only GitHub token raises GitHub's anonymous limit of
   60 requests an hour and reaches private repositories.

Admin rights are asked for only when a tool needs them: pkexec on Linux for apt, dnf,
pacman and snap, and a UAC prompt on Windows for Chocolatey.

## Build from source

```sh
npm install
npm run dev            # run the desktop app
npm run build          # installers for this OS
npm run android:build  # APK (needs the Android SDK, NDK and JDK 17)
cd src-tauri && cargo test
```

Pakyard is a [Tauri 2](https://tauri.app) app: Rust in `src-tauri/`, a dependency-free
HTML/CSS/JS window in `src/`, and a small Android plugin in `plugins/apk/` that hands
APKs to the system installer. See [SPEC.md](SPEC.md) for how it works.

---

Store editions for the Mac App Store and Google Play: see [STORES.md](STORES.md).

Pakyard is free, from [iokig](https://iokig.com). If it saves you time,
[a coffee on Ko-fi](https://ko-fi.com/slastrina) keeps it going.
