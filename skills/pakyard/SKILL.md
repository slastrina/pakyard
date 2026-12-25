---
name: pakyard
description: See and run software updates on the user's computer with the pakyard MCP tools (list_updates, track_app, update_packages and others). Use it when the user asks what's out of date, wants apps or packages updated or installed (Homebrew, winget, apt, npm, pip, macOS or Windows updates and more), or wants to follow an app's GitHub, GitLab or Codeberg releases.
---

# Pakyard

Pakyard keeps everything on the user's computer up to date: apps installed from GitHub,
GitLab and Codeberg releases, every package manager (Homebrew, Mac App Store, winget,
Chocolatey, Scoop, APT, DNF, Zypper, pacman, Flatpak, Snap, npm, pnpm, Yarn, pip, pipx, Poetry, uv,
Cargo, RubyGems) and the system's own updates (macOS Software Update, Windows Update,
Microsoft Store, Linux firmware).

## Which tool

- `list_updates`: everything with an update waiting. Start here for "what needs updating?".
  It runs every package manager, so it can take a while; pass `managers` to narrow it.
- `list_apps`: the release-tracked apps and their versions.
- `check_releases`: the newest release of a repository and which file fits this computer,
  without tracking it.
- `track_app`: follow an app's releases. It appears in the Pakyard window, where the user
  installs it. Use `track_only` for apps they install another way or CLI tools.
- `list_package_managers`, `search_packages`: what's available and what a manager offers.
- `install_package`, `update_packages`: change the system. Leave `package` out of
  `update_packages` to update everything that manager has outdated.

## Without the MCP tools

If the user has Pakyard's command line turned on, the same things work in a terminal with
`pls`: `pls outdated --json`, `pls search <words> --json`, `pls install <name> --with <manager> -y`,
`pls update <name>`, `pls info <owner/repo> --json`. `pls history` and `pls cleanup -n` only read. Pass `-y` (it otherwise asks) and
`--dry-run` to preview. `--brew`, `--npm`… pick a manager and `--cask` a Homebrew cask.
`pls sources --json` lists taps, repositories and registries; `pls source add <name> [url]`
adds one (ask first: it changes where packages come from). `pls run <name>` starts the user's own shortcuts; list them with
`pls shortcuts --json`.

## Rules

- **Read freely, change only when asked.** Don't install or update anything the user didn't
  ask for, and say what you're about to run first when it's more than one package.
- **Held** apps and packages are ones the user wants left alone: the tools skip them. Don't
  work around it; mention them if asked why something wasn't updated.
- **`security`** on an outdated package lists the known vulnerabilities its update fixes (only
  when the user turned that on). Put those first in a summary.
- **System updates** (`softwareupdate`, `windowsupdate`) can be large, may ask the user for an
  administrator password, and some need a restart. Tell the user before running them, and
  never restart for them.
- **Apps from releases** are installed from the Pakyard window, not through these tools:
  after `track_app`, tell the user to open Pakyard and press Install.
- Summarise results: counts per source and the notable ones (security updates, major
  versions), not every package.
- If a tool says a manager isn't installed, don't retry with another manager on your own.
