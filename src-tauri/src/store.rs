//! Everything Pakyard remembers, saved as one JSON file in the app's data folder.

use crate::sources::{Release, Repo};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppOptions {
    /// Consider pre-releases when looking for the newest version.
    pub prereleases: bool,
    /// A regular expression over asset names: which file to download.
    pub asset_filter: Option<String>,
    /// Android package name, read from the APK on first install.
    pub android_package: Option<String>,
    /// Watch releases and notify, but never download or install: for apps installed some
    /// other way, CLI tools, or releases with nothing that installs here.
    pub track_only: bool,
    /// Stay on the installed version: no updates offered until this is turned off.
    pub hold: bool,
    /// Don't offer this version; the one after it is offered as usual.
    pub skip_version: Option<String>,
    /// Install updates by itself after a background check (only where nothing has to be
    /// clicked, and never while the app is open).
    pub auto_update: bool,
}

/// The copy an update replaced, kept so it can be put back.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Previous {
    pub version: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedApp {
    pub id: String,
    pub repo: Repo,
    pub name: String,
    #[serde(default)]
    pub installed_version: Option<String>,
    #[serde(default)]
    pub latest: Option<Release>,
    /// A newer release with no download for this device (yet): `latest` is then the newest
    /// one that has it.
    #[serde(default)]
    pub ahead: Option<String>,
    #[serde(default)]
    pub options: AppOptions,
    #[serde(default)]
    pub last_checked: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
    /// Where the installed copy went (an .app, AppImage, …), when Pakyard knows.
    #[serde(default)]
    pub installed_path: Option<String>,
    #[serde(default)]
    pub added_at: u64,
    #[serde(default)]
    pub previous: Option<Previous>,
}

impl TrackedApp {
    /// Why the newest release isn't offered: "hold", "skip", or None when it is.
    pub fn held(&self) -> Option<&'static str> {
        if self.options.hold {
            return Some("hold");
        }
        let latest = self.latest.as_ref()?;
        (self.options.skip_version.as_deref() == Some(latest.version.as_str())).then_some("skip")
    }
}

/// A package kept at its version: every update (`version` None), or just one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    pub manager: String,
    pub id: String,
    /// The project folder it's held in; None for system-wide packages.
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub dir: String,
    /// The project-level package managers found in the folder.
    pub managers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub github_token: Option<String>,
    pub gitlab_token: Option<String>,
    /// Tokens for other hosts (self-hosted GitLab, Codeberg and other Forgejo/Gitea), by host.
    pub host_tokens: std::collections::BTreeMap<String, String>,
    /// Hours between background update checks; 0 turns them off.
    pub check_every_hours: u32,
    /// Also check when Pakyard is opened, on top of the schedule.
    pub check_on_open: bool,
    pub notify: bool,
    /// Background checks include package managers and system updates, not just apps.
    pub check_managers: bool,
    /// Android: keep checking tracked apps while Pakyard is closed.
    pub background_android: bool,
    /// Dual-screen devices: show the update list on the second screen.
    pub second_screen: bool,
    pub hidden_managers: Vec<String>,
    /// Shown, but left out of "Check again", the scheduled checks and `pls outdated`: their
    /// page still checks when it's opened.
    pub unchecked_managers: Vec<String>,
    pub theme: String,
    /// Check GitHub once a day for a newer Pakyard.
    pub update_check: bool,
    pub update_last_check: u64,
    pub update_latest: String,
    pub update_url: String,
    /// A newer Pakyard that has no build for this system (phones only).
    pub update_ahead: String,
    /// Start Pakyard when you log in (in the menu bar / tray, without a window).
    pub launch_at_login: bool,
    /// Show the menu bar / tray icon, and keep running there when the window closes.
    pub tray: bool,
    /// Discover shows Pakyard's own app lists (iokig's apps and the curated lists).
    pub catalogs_official: bool,
    /// More app lists: owner/repo, an https:// link to an index.json, or a folder here.
    pub catalogs: Vec<String>,
    /// Discover also shows apps for other systems, greyed out.
    pub discover_all: bool,
    /// The launcher: apps to open from Pakyard, and from the menu bar when `menu` is on.
    pub launcher: Vec<LaunchItem>,
    /// The menu bar / tray menu lists launcher apps (each one still opts in).
    pub tray_apps: bool,
    /// How the popover shows them: "grid" (icons) or "list" (rows that scroll).
    pub tray_layout: String,
    /// The welcome screens seen, by version: shown again when they gain something new.
    pub welcome: u32,
    /// Where notifications go: "desktop", "rattleboard" or "both".
    pub notify_to: String,
    /// The Rattleboard notifications go to.
    pub rattleboard: crate::rattleboard::Board,
    /// A copy of a program picked over the first on PATH ("gem" → "/opt/homebrew/bin/gem").
    pub program_paths: std::collections::BTreeMap<String, String>,
    /// Packages that stay where they are when everything else updates.
    pub held: Vec<Held>,
    /// Ask osv.dev which updates fix a known vulnerability.
    pub security_check: bool,
    /// The window's language ("system", or a code like "de").
    pub language: String,
    /// Keep the copy an update replaces, so it can be put back.
    pub keep_previous: bool,
}

impl Settings {
    pub fn is_held(&self, manager: &str, dir: Option<&std::path::Path>, p: &crate::managers::Package) -> bool {
        self.held.iter().any(|h| {
            h.manager == manager
                && h.id == p.id
                && h.dir.as_deref().map(std::path::Path::new) == dir
                && (h.version.is_none() || h.version == p.latest)
        })
    }
    /// Splits what's out of date into what to offer and what's held.
    pub fn split_held(&self, manager: &str, dir: Option<&std::path::Path>, list: Vec<crate::managers::Package>) -> (Vec<crate::managers::Package>, Vec<crate::managers::Package>) {
        list.into_iter().partition(|p| !p.held && !self.is_held(manager, dir, p))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LaunchItem {
    /// A Discover app ("<catalog>/<list>/<app>") or a tracked app ("app:<id>").
    pub key: String,
    pub name: String,
    /// Where it was last found, to open it quickly.
    pub path: Option<String>,
    /// Other names to look for it by.
    pub names: Vec<String>,
    /// Android: the package to open.
    pub package: Option<String>,
    /// Listed in the menu bar / tray menu.
    pub menu: bool,
    /// A command line to run instead of an app.
    pub command: Option<String>,
    /// The folder a command runs in.
    pub dir: Option<String>,
    /// Run the command in a terminal window (otherwise quietly in the background).
    pub terminal: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            github_token: None,
            gitlab_token: None,
            host_tokens: Default::default(),
            check_every_hours: 6,
            check_on_open: true,
            notify: true,
            check_managers: true,
            background_android: true,
            second_screen: true,
            hidden_managers: vec![],
            unchecked_managers: vec![],
            theme: "system".into(),
            update_check: true,
            update_last_check: 0,
            update_latest: String::new(),
            update_url: String::new(),
            update_ahead: String::new(),
            launch_at_login: false,
            tray: true,
            catalogs_official: true,
            catalogs: vec![],
            discover_all: false,
            launcher: vec![],
            tray_apps: false,
            tray_layout: "grid".into(),
            welcome: 0,
            notify_to: "desktop".into(),
            rattleboard: Default::default(),
            program_paths: Default::default(),
            held: vec![],
            keep_previous: true,
            security_check: false,
            language: "system".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Data {
    pub apps: Vec<TrackedApp>,
    pub workspaces: Vec<Workspace>,
    pub settings: Settings,
    /// When the last background check ran, so the schedule carries on across restarts.
    pub last_check: u64,
}

pub struct Store {
    path: PathBuf,
    pub data: Data,
}

impl Store {
    pub fn load(dir: PathBuf) -> Store {
        let path = dir.join("pakyard.json");
        let data: Data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        crate::platform::set_program_paths(&data.settings.program_paths);
        Store { path, data }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.data)?)?;
        std::fs::rename(tmp, &self.path)?;
        crate::platform::set_program_paths(&self.data.settings.program_paths);
        // The list Android's background check reads while Pakyard is closed.
        if cfg!(target_os = "android") {
            let set = &self.data.settings;
            let mut tokens = set.host_tokens.clone();
            if let Some(t) = set.github_token.clone().filter(|t| !t.is_empty()) {
                tokens.insert("github.com".into(), t);
            }
            if let Some(t) = set.gitlab_token.clone().filter(|t| !t.is_empty()) {
                tokens.insert("gitlab.com".into(), t);
            }
            let watch = serde_json::json!({
                "tokens": tokens,
                "apps": self.data.apps.iter().filter(|a| !a.options.hold).map(|a| serde_json::json!({
                    "id": a.id, "name": a.name, "repo": a.repo,
                    "installed": a.installed_version.clone().unwrap_or_default(),
                    "prereleases": a.options.prereleases,
                    "skip": a.options.skip_version.clone().unwrap_or_default(),
                    "androidPackage": a.options.android_package.clone().unwrap_or_default(),
                })).collect::<Vec<_>>(),
            });
            std::fs::write(self.watch_file(), serde_json::to_vec(&watch)?)?;
        }
        Ok(())
    }

    pub fn watch_file(&self) -> PathBuf {
        self.path.with_file_name("watch.json")
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}{:x}", nanos, N.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managers::Package;

    #[test]
    fn holds_and_skips() {
        let p = |id: &str, latest: &str| Package { latest: Some(latest.into()), ..Package::new(id, Some("1".into())) };
        let h = |id: &str, dir: Option<&str>, v: Option<&str>| Held { manager: "npm".into(), id: id.into(), dir: dir.map(Into::into), version: v.map(Into::into) };
        let s = Settings { held: vec![h("a", None, None), h("b", None, Some("2")), h("c", Some("/x"), None)], ..Default::default() };
        assert!(s.is_held("npm", None, &p("a", "9")));
        assert!(!s.is_held("pnpm", None, &p("a", "9")));
        assert!(s.is_held("npm", None, &p("b", "2")) && !s.is_held("npm", None, &p("b", "3")), "only the skipped version");
        assert!(!s.is_held("npm", None, &p("c", "2")) && s.is_held("npm", Some(std::path::Path::new("/x")), &p("c", "2")));
        let (go, held) = s.split_held("npm", None, vec![p("a", "2"), p("z", "2")]);
        assert_eq!((go.len(), held.len()), (1, 1));
    }

    #[test]
    fn older_saves_still_load() {
        let d: Data = serde_json::from_str(r#"{"apps":[{"id":"1","repo":{"kind":"github","host":"github.com","path":"a/b"},"name":"b","options":{"prereleases":false,"trackOnly":false}}],"settings":{"theme":"dark"}}"#).unwrap();
        assert_eq!(d.apps[0].held(), None);
        assert!(d.settings.keep_previous && d.settings.held.is_empty());
    }
}
