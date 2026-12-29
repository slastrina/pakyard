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
| **Linux** | APT, DNF, Zypper, pacman, Flatpak, Snap, Homebrew on Linux |
| **Languages, globally** | npm, pnpm, pip, pipx, uv tools, Cargo, RubyGems |
| **Languages, per project** | npm, pnpm, Yarn, pip (virtualenvs), Poetry, uv |

## Discover, the Launcher and the menu bar

<p align="center"><img src="docs/media/discover-dark.webp" width="900" alt="Pakyard's Discover page on the AI tools list: Claude, Claude Code, ChatGPT, Codex, Google Antigravity, Gemini CLI, Cursor, Kiro and Devin Desktop, each with the systems it runs on, whether it's installed and an Install or Open button"></p>

**Discover** is a shelf of apps worth having, in lists: iokig's own apps, then curated
**AI tools**, **developer tools**, **video**, **photo & design**, **audio & music**, **notes &
productivity**, **utilities**, **browsers & chat**, **games & emulators** and **virtual machines
& emulators**. Each app installs the best way for your system: a Homebrew cask on a Mac,
winget on Windows, Flathub on Linux, its signed GitHub release, the Mac App Store, Google Play,
or npm, pip and Cargo for command-line tools. Pakyard keeps it updated from then on. Apps for
other systems are one switch away, greyed out.

- **Anyone can add an app or a list** with a pull request: the lists are plain JSON in
  [`catalog/`](catalog/README.md), checked by CI, and Pakyard fetches them once a day.
- **Your own lists**: Settings → Discover takes another repository (`owner/repo`), a link to an
  index.json, or a file or folder on your computer, in the same format. Good for a team's
  toolkit. An exported app list works too: it gets its own tab in Discover, nothing is tracked
  until you install it, and you can remove the list any time.
- **A package manager you don't have yet?** Pakyard installs it for you with one you do:
  `mas` and `pipx` through Homebrew, pnpm through npm, uv through pipx, and so on.

<p align="center"><img src="docs/media/popover-dark.webp" width="300" alt="The menu bar popover: 151 updates waiting with Homebrew, RubyGems, pip and npm counts, a Review updates button, and a grid of app icons: Rattleboard, Tokenrunway, Slotload, Caffeinate Menubar, Visual Studio Code, Obsidian, Firefox, OBS Studio, Blender, Discord, Steam and Docker Desktop"> &nbsp; <img src="docs/media/launcher-dark.webp" width="560" alt="Pakyard's Launcher page: twelve apps with their icons, each with a Menu bar switch, and installed apps that could join below"></p>

The **Launcher** keeps the apps you use, and commands you run often (`npm run deploy` in
your project, in a terminal or quietly in the background). Click the menu bar or tray icon
for a panel with what's waiting, **Review updates**, and the launcher apps you've chosen, as
icons or a list. Type to find one; Enter opens it. Apps only show up there if you switch them
on, one by one.

**First run** (and once after upgrading) asks how you want Pakyard: light or dark, Discover on
or off, apps in the menu bar, running at login, how often to check, notifications, and on
Android, permission to install apps.

## `pls`: ask your computer nicely

Pakyard comes with a command line. Turn it on in **Settings → Command line**, then ask:

<p align="center"><img src="docs/media/pls-dark.webp" width="820" alt="A terminal: pls install ripgrep finds it in Homebrew, npm, pip, Cargo and RubyGems and asks which; pls info localsend/localsend shows the newest release and the DMG that fits this Mac; pls bind deploy makes a shortcut and pls run deploy runs it"></p>

```sh
pls install jq                       # finds it in Homebrew, winget, apt, npm, Cargo, pip…
pls install localsend/localsend      # an app straight from its GitHub releases
pls update                           # everything that's out of date, in one go
pls run deploy                       # a shortcut you bound to a script, app or command
```

`pls install` looks in every package manager you have at once. When a name lives in more
than one (say Homebrew *and* npm), it asks which you meant. Give it `owner/repo` or a
GitHub, GitLab or Codeberg link and it downloads the right release for your OS and CPU,
installs it the native way, and Pakyard tracks it from then on.

| Command | What it does |
|---|---|
| `pls install <name>` | Install a package, from whichever package manager has it (`--with brew` to choose) |
| `pls install <owner/repo \| link>` | Install an app from its releases, and track it |
| `pls uninstall <name>` | Remove a package, or move an app Pakyard installed to the Trash |
| `pls update [name]` | Update one thing, or everything (`--system` adds macOS / Windows updates) |
| `pls outdated` | What has an update waiting, grouped by source |
| `pls search <words>` | Search every package manager at once |
| `pls list` | Tracked apps and their versions (`--with npm` for a manager's packages) |
| `pls info <repo>` | The newest release, its notes, and which file fits this computer |
| `pls track <repo>` / `pls untrack <app>` | Follow an app's releases without installing / stop |
| `pls hold <name>` / `pls unhold <name>` | Leave an app or package at its version / let it update again |
| `pls back <app>` | Put back the version an app's last update replaced |
| `pls history` | What was installed, updated and removed, and what failed |
| `pls cleanup` | What old versions and caches take up, and clear it (asks first; `-n` only looks) |
| `pls setup save <file>` / `pls setup <file>` | Save this computer's apps and packages / install what's missing from that file |
| `pls run <name> [args…]` | Run a shortcut, an app Pakyard installed, or any app by name |
| `pls bind <name> <app \| script \| command>` | Make a shortcut (`--here` runs it in the current folder) |
| `pls unbind <name>` / `pls shortcuts` | Delete a shortcut / list them |
| `pls sources` | Each manager's taps, repositories, buckets, remotes and registries |
| `pls source add <name> [url]` | Add one: `user/repo`, `ppa:user/name`, `copr:user/project`, `flathub`, `@scope <url>`… |
| `pls source remove <name>` | Remove one |
| `pls tap <user/repo>` / `pls untap` | Homebrew taps (`pls bucket` for Scoop, `pls remote` for Flatpak) |
| `pls discover [list \| words]` | Browse and search the Discover lists; `pls install <app>` installs one the best way |
| `pls managers` | Which package managers pls can use here, and their versions |
| `pls version` | This Pakyard's version, and whether a newer one is out |
| `pls changelog [all \| version]` | Release notes: what's newer than yours, and your version's |
| `pls open` | Open the Pakyard window |
| `pls completions <zsh\|bash\|fish\|powershell>` | Tab completion, including your shortcut names |

Options work everywhere they make sense: `--with <manager>` or just `--brew`, `--npm`,
`--winget`… for any manager, `--cask` / `--formula` for one kind of Homebrew package,
`--dev` for a project's dev dependency, `--dir <project folder>` (a project's own npm, pnpm,
Yarn, pip, Poetry or uv packages), `--pre` (pre-releases), `-n`/`--dry-run`, `-y`/`--yes`
and `--json` for scripts.

```console
$ pls install ripgrep
Looking for ripgrep in brew, npm, pip, cargo, gem…
ripgrep is in more than one place:
  1. Homebrew   ripgrep
  2. npm        ripgrep 0.3.1  [ripgrep](https://github.com/BurntSushi/ripgrep) …
  3. pip        ripgrep 15.1.0  ripgrep is a line-oriented search tool that recur…
  4. Cargo      ripgrep 16.0.0  ripgrep is a line-oriented search tool that recur…
  5. RubyGems   ripgrep 0.1.4
Which one? [1]

$ pls bind notes /Applications/Obsidian.app
✓ pls run notes → /Applications/Obsidian.app (app)

$ cd ~/code/site && pls bind deploy "npm run build && npx wrangler deploy" --here
✓ pls run deploy → npm run build && npx wrangler deploy (command, in ~/code/site)

$ pls run deploy -- --env production     # extra words are passed along

$ pls install docker --cask             # the app, not the command-line formula
$ pls install vitest --dev               # a dev dependency of the project you're in
$ pls install bat --cargo

$ pls tap hashicorp/tap && pls install terraform
$ pls source add ppa:deadsnakes/ppa      # pls works out it's APT's
$ pls source add @acme https://npm.acme.dev
$ pls sources
Homebrew taps (2)
  hashicorp/tap  https://github.com/hashicorp/homebrew-tap
  slastrina/tap  https://github.com/slastrina/homebrew-tap
npm registries (2)
  registry  https://registry.npmjs.org/
  @acme     https://npm.acme.dev/

$ pls update typescript --dir ~/code/site
$ pls outdated --json | jq '.packages[].manager'
$ pls update --system -y                 # everything, OS updates included, no questions
```

pls keeps Pakyard itself up to date too: `pls outdated` lists a new Pakyard next to
everything else, `pls update` includes it (last), and `pls update pakyard` does just that,
with `brew upgrade` for the Homebrew cask or the signed release otherwise. When a new one is
out, other commands mention it in one line (checked at most once a day, and never with
Settings → "Check for updates" off). In the window, click the version in **Settings → About** for the
release notes.

Shortcuts are shared with the window (**Settings → Shortcuts for pls run**), and anything
`pls` installs shows up in Pakyard. If another tool on your PATH is already called `pls`,
Pakyard tells you and lets you pick a different name, like `please`.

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
- **Safe updates**: a download is checked against the SHA-256 its release publishes, when there
  is one. On a Mac the new copy is put together beside the old one and only swapped in once
  it's complete, so a failed update leaves the app you had, and an update signed by a
  different developer than the installed copy is stopped with an explanation.
- **Hold or skip**: right-click an app or package to keep it at its version, or pass over just
  one. Update all, `pls update` and agents leave held ones alone.
- **Go back**: Pakyard keeps the copy an update replaced, so an app from releases can go back
  in one click, or install any older release from its details (on Android the newer one is
  uninstalled first, which deletes its data). npm, pnpm, Yarn, pip, pipx, Poetry,
  uv, Cargo, winget and Chocolatey packages go back from the History page.
- **History**: every install, update and removal, from the window, `pls` or an agent, with the
  error when one failed. It stays on your device.
- **Automatic updates**, one app at a time and off unless you switch it on in the app's
  details. An app that's open is left until later.
- **Security fixes marked**: Settings → Mark security fixes shows which npm, pip, Cargo and gem
  updates fix a known vulnerability, and holds back a version reported as malicious. It asks
  [osv.dev](https://osv.dev), sending only the names and versions of out-of-date packages, so
  it's off until you turn it on.
- **Set up another computer**: Settings → Another computer saves one file with your apps, each
  manager's packages and sources, shortcuts and settings (no tokens). Open it on the other
  computer to see what's missing and install the parts you pick.
- **Clean up**: what old Homebrew versions, download caches and unused dependencies take up,
  with a button for each. It shows the command first and always asks.
- **Languages**: German, Spanish, French, Brazilian Portuguese, Japanese and Simplified Chinese
  for the main parts of the window; longer explanations are still in English.
  [Help translate it](src/i18n/README.md).
- **Keyboard and screen readers**: every control has a name, rows open with Enter, and the
  focus stays put when a page refreshes.
- **Projects**: add a folder and Pakyard spots `package.json`, `pnpm-lock.yaml`,
  `yarn.lock`, `pyproject.toml` (Poetry or uv), `requirements.txt` or a `.venv`, then lists
  installed packages, outdated ones, and lets you add, remove and upgrade in place.
- **What's changed**: click any package's name or version for its release notes since your
  version (from its GitHub, GitLab or Codeberg releases, or winget's own notes), plus its
  homepage, source and changelog.
- **Live activity drawer** streams each command's output as it runs. Changes queue up,
  one at a time per manager, and anything still waiting can be cancelled (pip has no
  "upgrade everything", so Update all queues each package).
  While Homebrew updates everything, each row follows along: waiting, updating, then
  updated (or failed), with a running count in the drawer. Anything that fails is listed
  in a dialog afterwards, with the error for each one.
- **Gems your Ruby can run**: RubyGems offers the newest release even when it needs a newer
  Ruby (macOS's own is 2.6). Pakyard checks each gem's Ruby requirement on rubygems.org and
  offers the newest version that runs on the Ruby in use, then installs exactly that one.
- **Hide a package manager, or stop checking it**: right-click one in the sidebar to hide
  it, or keep it there but leave it out of Check again, the scheduled
  checks and the Updates page. Settings → Package managers lists every one, hidden ones first,
  with both switches, so anything hidden can be brought back.
- **Pull to refresh** on touch screens, and the refresh button turns while a check runs.
  When GitHub (or another host) starts limiting requests, Pakyard stops asking it for the
  rest of that check, keeps each app's last result, and says once what a token would fix.
- **Select several at once**: Select above any list (apps from releases, a package
  manager's installed packages, updates or search results, the Updates page) ticks rows
  and offers what fits them all: install or update, uninstall or remove, stop tracking,
  mark as updated, or switch track-only on or off.
- **Checks that it worked**: an exit code of 0 isn't proof, so after an install or update
  Pakyard looks again. If nothing changed, the task is marked "no change" with the output
  kept, not "done". Cargo updates repeat the features a crate was first installed with, and
  when cargo says a crate's programs need a feature, Pakyard tries once more with it.
- **Which one**: each manager's page shows the exact program Pakyard runs (which `pip`,
  `uv` or `npm`), and any other copies further along your PATH: pick one with "Use this one"
  (Homebrew's Ruby over macOS's own, say). Every command in the activity log names the
  program it ran, and `pls` uses the copy you picked. `pls managers` shows it all.
- **Background checks** and notifications when a tracked app has a new release: on a schedule,
  and when Pakyard opens (a switch in Settings). If GitHub limits requests during one, the
  notification says so, and clicking it opens GitHub's guide to making a token.
- **F-Droid and IzzyOnDroid** apps, by their page's link: Pakyard picks the build for the
  phone's processor, and installs and updates it like any release. On Android, Discover's
  search finds them too: F-Droid gets the words only when you tap Search F-Droid.
- **On this phone** (Android) lists apps installed some other way, so Pakyard can take over
  their updates: ones from F-Droid, ones in Pakyard's lists, and ones installed by hand (Find
  asks F-Droid and IzzyOnDroid about that app, and only when tapped). Google Play's updates
  can't be read by other apps, so there's a button that opens Play's own list. An update
  signed by someone other than the installed copy is stopped with an explanation.
- **Home screen widget** on Android: how many apps have an update. One cell shows the number;
  stretched wider, it says it in words. Settings → Add the widget.
- **Import and export** your list. Import reads a Pakyard export, another Android app
  updater's export (its pre-release and APK filter settings come along), any JSON list of
  `url`s, or one repository link per line. Importing over your list merges: new apps are
  added, ones you already track are filled in, nothing is removed or overwritten. Exports are
  always Pakyard's own format. Import from a file, pasted text, or a link (Settings → Import,
  or Discover → Add a list → Apps to track). On Android, open an exported `.json` with
  Pakyard ("Open with"), or share the file or a link to it to Pakyard. Entries that are
  download pages rather than repositories are listed as not imported, not tracked wrongly.
- **Sources**: each manager's page has a tab for its Homebrew taps, APT repositories and
  PPAs, dnf repos and Copr projects, Flatpak remotes, Scoop buckets, winget and Chocolatey
  sources, npm registries, pip indexes and RubyGems sources: add and remove them there.
- **Uninstall from Discover**: an installed app's details show the source it came from, with
  Uninstall; the other sources wait until it's gone, so you don't end up with two copies.
- **Discover**: iokig's apps and curated lists (AI, developer, video, photo, audio, games,
  virtual machines…) that install the best way for each system. Add your own lists.
- **Launcher and menu bar panel**: your apps and commands, one click away; ⌘Q keeps Pakyard in
  the menu bar.
- **Notifications on a Rattleboard**: send them to the desktop, a
  [Rattleboard](https://iokig.com/rattleboard) split-flap board (this computer's, or one on your
  network by its pair link), or both. If the board can't be reached, the desktop gets it.
- **System updates** next to everything else: macOS Software Update, Windows Update,
  Microsoft Store apps, Linux firmware (fwupd) and new Ubuntu releases (never part of Update
  all: that one you start yourself).
- **Menu bar / system tray** icon with the update count, **start at login**, background
  checks on your schedule with **notifications** (on Android too, while Pakyard is closed).
- **Foldables and dual screens**: the sources pane sits either side of a fold's hinge, and
  dual-screen handhelds such as the AYN Thor show the update list on the second screen.
- **Agents (MCP)**: Settings → Agents connects Claude Code, Claude Desktop, Cursor, Codex,
  Gemini CLI, opencode and VS Code to Pakyard's MCP server (`pakyard --mcp`) and adds a
  Pakyard skill, after showing the exact config edits. Agents can list what's out of date,
  track apps, search, install and update packages, and only change things when you ask.
- **`pls` command line**: install, update, search and run things from any terminal, with
  shortcuts (`pls run deploy`), dry runs, JSON output and shell completions.
- **Track only**: follow an app's releases and get notified without Pakyard installing it.
- **Updates itself** from GitHub releases (signed), or with `brew upgrade` for Homebrew installs.
- **Private by design**: no account, no telemetry. Tokens stay on the device; without one,
  Pakyard borrows your GitHub CLI login to avoid GitHub's anonymous rate limit. Settings →
  Access tokens says which one it's using, for which account, and how many checks are left.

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
zypper, pacman and snap, and a UAC prompt on Windows for Chocolatey.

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

## Licence

[Apache 2.0](LICENSE). The Pakyard and iokig names and logos aren't covered by it: see
[NOTICE](NOTICE).

Pakyard is free, from [iokig](https://iokig.com). If it saves you time,
[a coffee on Ko-fi](https://ko-fi.com/slastrina) keeps it going.
