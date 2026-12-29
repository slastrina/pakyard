# Pakyard's app lists

These are the lists in Pakyard's **Discover** page: iokig's own apps, then curated lists of
apps worth having. Pakyard fetches them from here once a day (and ships a copy, for offline
use), so a merged pull request reaches everyone without a new release.

## Suggest an app

1. Pick the list it belongs in under [`lists/`](lists) (an app can be in more than one).
2. Add an entry, ideally with more than one way to get it, so every system is covered:

```json
{
  "id": "localsend",
  "name": "LocalSend",
  "description": "Send files to nearby devices over your own network, no account.",
  "homepage": "https://localsend.org",
  "platforms": ["macos", "windows", "linux", "android"],
  "sources": {
    "brew": "localsend",
    "winget": "LocalSend.LocalSend",
    "flatpak": "org.localsend.localsend_app",
    "release": "localsend/localsend",
    "play": "org.localsend.localsend_app"
  }
}
```

3. Run `python3 catalog/check.py --online` (it looks every source up), and open the pull request.

## Sources

| Key | What it is | Systems |
|---|---|---|
| `brew` | Homebrew cask (`user/tap/name` for a tap's) | macOS |
| `formula` | Homebrew formula | macOS, Linux |
| `mas` | Mac App Store id (`497799835`) | macOS |
| `winget`, `msstore`, `scoop`, `choco` | Package id | Windows |
| `flatpak` (Flathub), `snap`, `apt`, `dnf`, `zypper`, `pacman` | Package id | Linux |
| `npm`, `pnpm`, `yarn`, `pip`, `pipx`, `uv`, `cargo`, `gem` | Package name | all desktops |
| `release` | GitHub `owner/repo`: Pakyard picks the right file and keeps it updated | desktops; Android if `platforms` says so |
| `play` | Google Play package (opens the store) | Android |
| `appstore` | App Store link | iPhone (shown as a link) |
| `chrome` | Chrome Web Store extension id | desktops |
| `web` | A page to open | all |

Pakyard offers the best source for each system (the native package manager first, then the
release) and the rest as alternatives. A source can be narrowed with
`{"id": "…", "platforms": ["android"]}`, and an app with `"platforms"`. `"launcher": false` keeps
an app out of the Launcher (command-line tools, and Pakyard itself). `"minMacos": "27"` says the
oldest macOS it runs on: older Macs see what it needs instead of an Install button. For a release Pakyard can't
install, `"options": {"trackOnly": true}` makes the button say **Track**: people are told about new
versions and install them themselves.

## Rules

- Apps people would recommend to a friend: no malware, no abandonware, no paid-only trials
  dressed up as free.
- Plain descriptions under 160 characters, written for someone who's never heard of it.
- Ids are lower-case letters, digits, `.` and `-`, unique within a list.

## Your own lists

The same format works anywhere: a repository, a web server or a folder. The smallest list is
two files. `catalog/index.json` names the lists:

```json
{
  "schema": 1,
  "name": "My lists",
  "description": "What I install on every new machine.",
  "lists": [{ "id": "picks", "file": "lists/picks.json" }]
}
```

and `catalog/lists/picks.json` holds the apps, in the same form as above:

```json
{
  "schema": 1,
  "id": "picks",
  "name": "My picks",
  "description": "Apps I'd recommend.",
  "apps": [
    { "id": "localsend", "name": "LocalSend", "description": "Send files to nearby devices.", "sources": { "brew": "localsend", "release": "localsend/localsend" } }
  ]
}
```

Add it in Pakyard from Discover → Add a list (or Settings → Discover) as
`owner/repo`: Pakyard looks for `catalog/index.json`, then `index.json`. A link to an
`index.json` or to a single list file works too, and so does a folder on your computer. Share
the `owner/repo` and anyone can add the same list.

An exported app list (Settings → Export, another updater's export, or repository links one per
line) can be added the same way, and shows up as a list named after the file. To track all its
apps instead, use Apps from releases → Import.
