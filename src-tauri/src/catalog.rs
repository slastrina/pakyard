//! App lists for Discover: iokig's own apps and curated lists from Pakyard's repository
//! (`catalog/` there, open to pull requests), plus any lists the user adds: another
//! repository, a link to an index.json, or a file or folder on this computer. An exported app
//! list (Pakyard's, another updater's, or plain repository links) is turned into a list too.
//!
//! An app names where it comes from in `sources`: any of Pakyard's package managers
//! (brew = a cask, formula, mas, winget, choco, scoop, msstore, apt, dnf, pacman, flatpak,
//! snap, npm, pnpm, yarn, pip, pipx, uv, cargo, gem), a GitHub release (`release`), or a page
//! to open (appstore, play, chrome, web). Each source works on some systems; the app runs on
//! the ones its sources cover, narrowed by its own `platforms` and a source's.
//!
//! Lists are cached in the data folder and fetched again once a day. The official lists also
//! ship inside Pakyard, so Discover works offline and on first launch.

use crate::platform::Os;
use crate::store::AppOptions;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const OFFICIAL: &str = "https://raw.githubusercontent.com/slastrina/pakyard/main/catalog/index.json";
const DAY_MS: u64 = 24 * 3600 * 1000;
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_LISTS: usize = 50;
const MAX_APPS: usize = 1000;

/// The official lists as of this build.
const BUNDLED: &[(&str, &str)] = &[
    ("index.json", include_str!("../../catalog/index.json")),
    ("lists/iokig.json", include_str!("../../catalog/lists/iokig.json")),
    ("lists/dev.json", include_str!("../../catalog/lists/dev.json")),
    ("lists/ai.json", include_str!("../../catalog/lists/ai.json")),
    ("lists/video.json", include_str!("../../catalog/lists/video.json")),
    ("lists/photo.json", include_str!("../../catalog/lists/photo.json")),
    ("lists/audio.json", include_str!("../../catalog/lists/audio.json")),
    ("lists/productivity.json", include_str!("../../catalog/lists/productivity.json")),
    ("lists/utilities.json", include_str!("../../catalog/lists/utilities.json")),
    ("lists/internet.json", include_str!("../../catalog/lists/internet.json")),
    ("lists/games.json", include_str!("../../catalog/lists/games.json")),
    ("lists/systems.json", include_str!("../../catalog/lists/systems.json")),
];

// ── The files ───────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RawIndex {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    lists: Vec<RawRef>,
}

#[derive(Deserialize)]
struct RawRef {
    file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RawList {
    pub id: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub apps: Vec<RawApp>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RawApp {
    pub id: String,
    pub name: String,
    pub description: String,
    pub homepage: Option<String>,
    pub icon: Option<String>,
    pub platforms: Option<Vec<String>>,
    pub sources: BTreeMap<String, SourceVal>,
    /// false: never offered for the launcher or the menu bar (Pakyard itself).
    pub launcher: Option<bool>,
    /// The oldest macOS it runs on ("27", "14.4").
    #[serde(rename = "minMacos", skip_serializing_if = "Option::is_none")]
    pub min_macos: Option<String>,
    /// From an exported app list: the settings to track it with when it's installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<AppOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SourceVal {
    Id(String),
    Full { id: String, #[serde(default)] platforms: Option<Vec<String>> },
}

impl SourceVal {
    fn id(&self) -> &str {
        match self {
            SourceVal::Id(s) => s,
            SourceVal::Full { id, .. } => id,
        }
    }
    fn platforms(&self) -> Option<&Vec<String>> {
        match self {
            SourceVal::Id(_) => None,
            SourceVal::Full { platforms, .. } => platforms.as_ref(),
        }
    }
}

/// What's cached per catalog.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Cached {
    url: String,
    name: String,
    description: String,
    lists: Vec<RawList>,
    fetched_at: u64,
    error: Option<String>,
}

// ── What the window and pls see ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub key: String,
    pub url: String,
    pub name: String,
    pub description: String,
    pub official: bool,
    pub fetched_at: u64,
    pub error: Option<String>,
    pub lists: Vec<List>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct List {
    pub id: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub apps: Vec<App>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct App {
    /// Unique across catalogs: "<catalog>/<list>/<app>".
    pub key: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub homepage: Option<String>,
    pub icon: Option<String>,
    /// Where it runs: macos, windows, linux, android, and ios for App Store links.
    pub platforms: Vec<String>,
    /// Runs (or has a page) on this system.
    pub supported: bool,
    /// Why it doesn't run here although it's for this system: "macOS 27".
    pub needs: Option<String>,
    pub launcher: bool,
    /// Ways to get it here, best first.
    pub routes: Vec<Route>,
    /// Every source, for "also on" and the other-systems view.
    pub all: Vec<Route>,
    pub options: Option<AppOptions>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    /// A manager id, or release / appstore / play / chrome / web.
    pub kind: String,
    pub id: String,
    pub label: String,
    /// "install" (through a manager or a release) or "link" (open a page).
    pub action: &'static str,
    /// The manager is installed here (always true for releases and links).
    pub available: bool,
    pub platforms: Vec<String>,
    pub url: Option<String>,
}

// ── Sources ─────────────────────────────────────────────────────────────────────────

const DESKTOP: &[&str] = &["macos", "windows", "linux"];

fn os_name(os: Os) -> &'static str {
    match os {
        Os::Macos => "macos",
        Os::Windows => "windows",
        Os::Linux => "linux",
        Os::Android => "android",
    }
}

/// (systems, label, action) for a source kind; None for kinds Pakyard doesn't know.
fn kind_info(kind: &str, _id: &str) -> Option<(&'static [&'static str], String, &'static str)> {
    let mgr = |name: &str| name.to_string();
    Some(match kind {
        "brew" => (&["macos"], mgr("Homebrew"), "install"),
        "formula" => (&["macos", "linux"], mgr("Homebrew"), "install"),
        "mas" => (&["macos"], mgr("Mac App Store"), "install"),
        "winget" => (&["windows"], mgr("winget"), "install"),
        "msstore" => (&["windows"], mgr("Microsoft Store"), "install"),
        "scoop" => (&["windows"], mgr("Scoop"), "install"),
        "choco" => (&["windows"], mgr("Chocolatey"), "install"),
        "flatpak" => (&["linux"], mgr("Flathub"), "install"),
        "snap" => (&["linux"], mgr("Snap"), "install"),
        "apt" => (&["linux"], mgr("APT"), "install"),
        "dnf" => (&["linux"], mgr("dnf"), "install"),
        "zypper" => (&["linux"], mgr("Zypper"), "install"),
        "pacman" => (&["linux"], mgr("pacman"), "install"),
        "npm" | "pnpm" | "yarn" => (DESKTOP, mgr(kind), "install"),
        "pip" | "pipx" | "uv" => (DESKTOP, mgr(kind), "install"),
        "cargo" => (DESKTOP, mgr("Cargo"), "install"),
        "gem" => (DESKTOP, mgr("RubyGems"), "install"),
        "release" => (DESKTOP, mgr("GitHub release"), "install"),
        // A repository on any host, from an exported list: which systems it's for isn't known.
        "repo" => (&["macos", "windows", "linux", "android"], mgr("Releases"), "install"),
        "play" => (&["android"], mgr("Google Play"), "link"),
        "appstore" => (&["ios"], mgr("App Store"), "link"),
        "chrome" => (DESKTOP, mgr("Chrome Web Store"), "link"),
        "web" => (&["macos", "windows", "linux", "android"], mgr("Website"), "link"),
        _ => return None,
    })
}

/// Which manager runs a source (brew casks and formulae are both Homebrew).
pub fn manager_of(kind: &str) -> Option<&'static str> {
    match kind {
        "brew" | "formula" => Some("brew"),
        "release" | "repo" | "play" | "appstore" | "chrome" | "web" => None,
        k => crate::managers::get(k).map(|m| m.meta().id),
    }
}

fn link_of(kind: &str, id: &str) -> Option<String> {
    match kind {
        "play" => Some(format!("https://play.google.com/store/apps/details?id={id}")),
        "chrome" => Some(format!("https://chromewebstore.google.com/detail/{id}")),
        "appstore" | "web" | "repo" => Some(id.to_string()),
        "release" => Some(format!("https://github.com/{id}/releases/latest")),
        _ => None,
    }
}

/// Best first, for each system: the native manager, then a release, then the rest.
fn rank(kind: &str, id: &str, os: Os) -> u8 {
    let order: &[&str] = match os {
        Os::Macos => &["brew", "mas", "release", "repo", "brewtap", "formula", "npm", "pnpm", "pip", "pipx", "uv", "cargo", "gem", "chrome", "web", "appstore"],
        Os::Windows => &["winget", "msstore", "scoop", "choco", "release", "repo", "npm", "pnpm", "pip", "pipx", "uv", "cargo", "gem", "chrome", "web"],
        Os::Linux => &["flatpak", "release", "repo", "snap", "apt", "dnf", "zypper", "pacman", "formula", "npm", "pnpm", "pip", "pipx", "uv", "cargo", "gem", "chrome", "web"],
        Os::Android => &["release", "repo", "play", "web"],
    };
    // A cask from someone's tap comes after their own release: it needs the tap trusted.
    let k = if kind == "brew" && id.contains('/') { "brewtap" } else { kind };
    order.iter().position(|x| *x == k).unwrap_or(order.len()) as u8
}

fn installed(program: &str) -> bool {
    crate::platform::find_program(program).is_some()
}

/// This Mac's version, read once ("27.3.1"); None elsewhere.
fn macos_version() -> Option<&'static str> {
    static V: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let out = std::process::Command::new("/usr/bin/sw_vers").arg("-productVersion").output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|v| !v.is_empty())
    })
    .as_deref()
}

/// "macOS 27" when this Mac is older than the app needs.
fn needs_newer(min: Option<&str>, have: Option<&str>) -> Option<String> {
    let (min, have) = (min?, have?);
    crate::version::is_newer(min, have).then(|| format!("macOS {min}"))
}

fn resolve(catalog: &str, list: &str, a: &RawApp, os: Os, have: &dyn Fn(&str) -> bool) -> App {
    let here = os_name(os);
    let mut all = vec![];
    for (kind, v) in &a.sources {
        let Some((base, label, action)) = kind_info(kind, v.id()) else { continue };
        let mut plats: Vec<String> = match v.platforms() {
            Some(p) => p.clone(),
            None => base.iter().map(|s| s.to_string()).collect(),
        };
        // An app's platforms narrow its sources (a release that's only for Android, say).
        if let Some(ap) = &a.platforms {
            if kind != "appstore" && kind != "web" {
                plats.retain(|p| ap.contains(p));
                // A release names where it runs only through the app's platforms.
                if kind == "release" && v.platforms().is_none() && ap.iter().any(|p| p == "android") && !plats.iter().any(|p| p == "android") {
                    plats.push("android".into());
                }
            }
        }
        let available = match manager_of(kind) {
            Some(m) => crate::managers::get(m).is_some_and(|mm| have(mm.meta().program)),
            None => true,
        };
        all.push(Route { kind: kind.clone(), id: v.id().to_string(), label, action, available, platforms: plats, url: link_of(kind, v.id()) });
    }
    let mut routes: Vec<Route> = all.iter().filter(|r| r.platforms.iter().any(|p| p == here)).cloned().collect();
    routes.sort_by_key(|r| (!r.available, rank(&r.kind, &r.id, os)));
    let mut platforms: Vec<String> = vec![];
    for r in &all {
        if r.kind == "web" {
            continue;
        }
        for p in &r.platforms {
            if !platforms.contains(p) {
                platforms.push(p.clone());
            }
        }
    }
    let order = ["macos", "windows", "linux", "android", "ios"];
    platforms.sort_by_key(|p| order.iter().position(|o| o == p).unwrap_or(9));
    let only_pages = all.iter().all(|r| r.kind == "web" || r.kind == "appstore");
    let needs = if os == Os::Macos { needs_newer(a.min_macos.as_deref(), macos_version()) } else { None };
    let runs = routes.iter().any(|r| r.kind != "web") || (only_pages && routes.iter().any(|r| r.kind == "web"));
    App {
        key: format!("{catalog}/{list}/{}", a.id),
        id: a.id.clone(),
        name: a.name.clone(),
        description: a.description.clone(),
        homepage: a.homepage.clone(),
        icon: a.icon.clone(),
        platforms,
        supported: runs && needs.is_none(),
        needs,
        launcher: a.launcher.unwrap_or(true) && routes.iter().any(|r| r.action == "install"),
        routes,
        all,
        options: a.options.clone(),
    }
}

// ── Checking what arrives ───────────────────────────────────────────────────────────

fn clip(s: &str, n: usize) -> String {
    s.trim().chars().take(n).collect()
}

fn https(s: &Option<String>) -> Option<String> {
    s.as_ref().filter(|u| u.starts_with("https://") && u.len() < 500).cloned()
}

fn good_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
}

/// Keeps what Pakyard can show and run safely; drops the rest.
fn clean(mut l: RawList) -> Option<RawList> {
    if !good_id(&l.id) || l.name.trim().is_empty() {
        return None;
    }
    l.name = clip(&l.name, 60);
    l.description = clip(&l.description, 300);
    l.icon = l.icon.map(|i| clip(&i, 20));
    let mut seen = std::collections::HashSet::new();
    l.apps = l
        .apps
        .into_iter()
        .take(MAX_APPS)
        .filter(|a| good_id(&a.id) && !a.name.trim().is_empty() && seen.insert(a.id.clone()))
        .map(|mut a| {
            a.name = clip(&a.name, 60);
            a.description = clip(&a.description, 200);
            a.homepage = https(&a.homepage);
            a.icon = https(&a.icon);
            a.min_macos = a.min_macos.filter(|v| v.len() < 12 && v.starts_with(|c: char| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_digit() || c == '.'));
            a.sources.retain(|k, v| {
                let id = v.id();
                kind_info(k, id).is_some()
                    && !id.is_empty()
                    && id.len() < 300
                    && match k.as_str() {
                        "appstore" | "web" => id.starts_with("https://"),
                        "repo" => id.starts_with("https://") && !id.contains(char::is_whitespace) && crate::sources::parse(id).is_ok(),
                        "release" => id.split('/').count() == 2 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '.' | '_')),
                        // Package ids go to a command line as one argument: no spaces or options.
                        _ => !id.starts_with('-') && !id.chars().any(|c| c.is_whitespace() || c.is_control()),
                    }
            });
            a
        })
        .filter(|a| !a.sources.is_empty())
        .collect();
    Some(l)
}

// ── Exported app lists ──────────────────────────────────────────────────────────────

/// Pages about an app rather than a repository with releases.
const STORE_PAGES: &[&str] = &["play.google.com", "apps.apple.com", "www.apkmirror.com", "apkpure.com", "apkpure.net"];

/// "https://x.dev/my-apps.json?raw=1" → "my-apps".
fn stem(base: &str) -> String {
    let path = if base.starts_with("https://") { base.split(['?', '#']).next().unwrap_or(base) } else { base };
    let file = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
    let s = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file).trim();
    if s.is_empty() { "Imported apps".into() } else { s.to_string() }
}

/// An exported app list (see `import.rs` for what it reads) as a list to browse. Only the apps
/// are taken: an export's settings and projects stay out of it.
fn from_export(text: &str, base: &str) -> Option<RawList> {
    let mut apps = vec![];
    for inc in crate::import::parse(text).apps {
        let url = inc.url.trim().to_string();
        if url.contains(char::is_whitespace) {
            continue;
        }
        let page = url::Url::parse(&url).ok().and_then(|u| u.host_str().map(|h| STORE_PAGES.contains(&h))).unwrap_or(false);
        let (source, id, name, about) = match crate::sources::parse(&url) {
            Ok(repo) if !page => {
                let id = repo.path.replace('/', "_");
                let id = if repo.host == "github.com" { id } else { format!("{}_{id}", repo.host) };
                (("repo", repo.web_url()), id, repo.name().to_string(), format!("{} on {}", repo.path, repo.host))
            }
            _ if url.starts_with("https://") => {
                let about = url.trim_start_matches("https://").to_string();
                (("web", url.clone()), key_of(&url), about.clone(), about)
            }
            _ => continue,
        };
        apps.push(RawApp {
            id: if good_id(&id) { id } else { key_of(&url) },
            name: inc.name.unwrap_or(name),
            description: about,
            homepage: Some(source.1.clone()),
            // F-Droid's apps are Android's alone.
            platforms: crate::sources::parse(&url).is_ok_and(|r| r.kind == crate::sources::SourceKind::Fdroid).then(|| vec!["android".into()]),
            sources: BTreeMap::from([(source.0.to_string(), SourceVal::Id(source.1))]),
            options: Some(inc.options),
            ..Default::default()
        });
    }
    let name = stem(base);
    let l = clean(RawList { id: key_of(base), name, description: String::new(), icon: None, apps })?;
    (!l.apps.is_empty()).then_some(l)
}

/// Where lists added from a file are kept, so they outlive the file.
fn saved_dir() -> PathBuf {
    cache_dir().with_file_name("lists")
}

/// Adds a list from a file: keeps a copy, and returns where it is (for the settings). An
/// index stays where it is, because it names other files beside it.
pub fn save_file(path: &str, text: &str) -> Result<String, String> {
    if text.len() > MAX_BYTES {
        return Err("That file is too big for a list".into());
    }
    let list = match parse_text(text, path)? {
        Parsed::Index(_) => return Ok(path.to_string()),
        Parsed::List(l) => l,
    };
    let dir = saved_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't save the list: {e}"))?;
    let to = dir.join(format!("{}.json", key_of(path)));
    std::fs::write(&to, serde_json::to_vec_pretty(&list).unwrap_or_default()).map_err(|e| format!("Couldn't save the list: {e}"))?;
    Ok(to.to_string_lossy().into_owned())
}

/// Forgets a list the user removed: its cached copy, and the saved one if it came from a file.
/// Never touches the user's own files.
pub fn forget(input: &str) {
    let input = input.trim();
    let _ = std::fs::remove_file(cache_dir().join(format!("{}.json", key_of(input))));
    let p = Path::new(input);
    if p.parent() == Some(saved_dir().as_path()) {
        let _ = std::fs::remove_file(p);
    }
}

// ── Fetching ────────────────────────────────────────────────────────────────────────

/// Where a catalog lives: "owner/repo" on GitHub, a link, or a path here.
enum Place {
    Web(Vec<String>),
    Local(PathBuf),
}

fn place(input: &str) -> Result<Place, String> {
    let s = input.trim();
    if s.starts_with("https://") {
        return Ok(Place::Web(vec![s.to_string()]));
    }
    if s.starts_with("http://") {
        return Err("Use an https:// link".into());
    }
    if let Some(p) = s.strip_prefix("file://") {
        return Ok(Place::Local(PathBuf::from(p)));
    }
    let looks_local = s.starts_with('/') || s.starts_with('~') || s.starts_with('.') || s.chars().nth(1) == Some(':');
    if looks_local {
        let p = match s.strip_prefix("~/") {
            Some(rest) => PathBuf::from(crate::platform::home_dir().unwrap_or_default()).join(rest),
            None => PathBuf::from(s),
        };
        return Ok(Place::Local(p));
    }
    let gh = s.trim_start_matches("github.com/").trim_end_matches('/');
    let parts: Vec<&str> = gh.split('/').collect();
    if parts.len() == 2 && parts.iter().all(|p| good_id(p)) {
        return Ok(Place::Web(vec![
            format!("https://raw.githubusercontent.com/{gh}/HEAD/catalog/index.json"),
            format!("https://raw.githubusercontent.com/{gh}/HEAD/index.json"),
        ]));
    }
    Err(format!("{s} isn't a repository (owner/repo), an https:// link or a folder"))
}

async fn fetch_text(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let r = http.get(url).timeout(Duration::from_secs(15)).send().await.map_err(|_| format!("Couldn't reach {url}"))?;
    if !r.status().is_success() {
        return Err(format!("{url} answered {}", r.status().as_u16()));
    }
    let b = r.bytes().await.map_err(|_| "Network error".to_string())?;
    if b.len() > MAX_BYTES {
        return Err(format!("{url} is too big for a list"));
    }
    String::from_utf8(b.to_vec()).map_err(|_| format!("{url} isn't text"))
}

enum Parsed {
    Index(RawIndex),
    List(RawList),
}

/// An index, a single list, or an exported app list turned into one.
fn parse_text(text: &str, base: &str) -> Result<Parsed, String> {
    let start = text.trim_start();
    if start.starts_with('<') {
        return Err("That's a web page, not a list: link to the file itself (on GitHub, its Raw link)".into());
    }
    if start.starts_with(['{', '[']) {
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("Not a list Pakyard understands: {e}"))?;
        if v.get("lists").is_some() {
            return serde_json::from_value(v).map(Parsed::Index).map_err(|e| format!("Not an index Pakyard understands: {e}"));
        }
        if v.get("apps").is_some() && v.get("id").is_some() {
            let l: RawList = serde_json::from_value(v).map_err(|e| format!("Not a list Pakyard understands: {e}"))?;
            return clean(l).map(Parsed::List).ok_or("The list needs an id and a name".into());
        }
    }
    from_export(text, base).map(Parsed::List).ok_or("No apps found in that list".into())
}

/// Reads an index (or a single list) and every list it names.
async fn read_catalog(get: impl Fn(String) -> futures_util::future::BoxFuture<'static, Result<String, String>>, base: &str, join: impl Fn(&str, &str) -> Result<String, String>) -> Result<Cached, String> {
    let text = get(base.to_string()).await?;
    let idx = match parse_text(&text, base)? {
        Parsed::Index(i) => i,
        Parsed::List(l) => return Ok(Cached { url: base.into(), name: l.name.clone(), description: l.description.clone(), lists: vec![l], ..Default::default() }),
    };
    let mut lists = vec![];
    let mut problems = vec![];
    for r in idx.lists.iter().take(MAX_LISTS) {
        let at = match join(base, &r.file) {
            Ok(u) => u,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        match get(at.clone()).await.and_then(|t| serde_json::from_str::<RawList>(&t).map_err(|e| format!("{}: {e}", r.file))) {
            Ok(l) => match clean(l) {
                Some(l) => lists.push(l),
                None => problems.push(format!("{} needs an id and a name", r.file)),
            },
            Err(e) => problems.push(e),
        }
    }
    Ok(Cached {
        url: base.into(),
        name: clip(idx.name.as_deref().unwrap_or("App lists"), 60),
        description: clip(idx.description.as_deref().unwrap_or(""), 300),
        lists,
        error: (!problems.is_empty()).then(|| problems.join("; ")),
        ..Default::default()
    })
}

async fn fetch(http: &reqwest::Client, input: &str) -> Result<Cached, String> {
    match place(input)? {
        Place::Web(urls) => {
            let mut last = String::new();
            for u in urls {
                let h = http.clone();
                let get = move |url: String| -> futures_util::future::BoxFuture<'static, Result<String, String>> {
                    let h = h.clone();
                    Box::pin(async move { fetch_text(&h, &url).await })
                };
                let join = |base: &str, file: &str| -> Result<String, String> {
                    let b = url::Url::parse(base).map_err(|_| "Bad link".to_string())?;
                    let j = b.join(file).map_err(|_| format!("Bad file {file}"))?;
                    if j.scheme() != "https" {
                        return Err(format!("{file} isn't on https"));
                    }
                    Ok(j.to_string())
                };
                match read_catalog(get, &u, join).await {
                    Ok(c) => return Ok(c),
                    Err(e) => last = e,
                }
            }
            Err(last)
        }
        Place::Local(p) => {
            let file = if p.is_dir() {
                [p.join("index.json"), p.join("catalog/index.json")].into_iter().find(|f| f.is_file()).ok_or(format!("No index.json in {}", p.display()))?
            } else {
                p
            };
            let get = |path: String| -> futures_util::future::BoxFuture<'static, Result<String, String>> {
                Box::pin(async move {
                    let meta = std::fs::metadata(&path).map_err(|_| format!("Can't read {path}"))?;
                    if meta.len() as usize > MAX_BYTES {
                        return Err(format!("{path} is too big for a list"));
                    }
                    std::fs::read_to_string(&path).map_err(|_| format!("Can't read {path}"))
                })
            };
            let join = |base: &str, f: &str| -> Result<String, String> {
                Ok(Path::new(base).parent().unwrap_or(Path::new(".")).join(f).to_string_lossy().into_owned())
            };
            read_catalog(get, &file.to_string_lossy(), join).await
        }
    }
}

fn bundled() -> Cached {
    let find = |f: &str| BUNDLED.iter().find(|(p, _)| *p == f).map(|(_, t)| *t);
    let idx: RawIndex = serde_json::from_str(find("index.json").unwrap_or("{}")).unwrap_or(RawIndex { name: None, description: None, lists: vec![] });
    Cached {
        url: OFFICIAL.into(),
        name: idx.name.clone().unwrap_or_else(|| "Pakyard".into()),
        description: idx.description.clone().unwrap_or_default(),
        lists: idx.lists.iter().filter_map(|r| find(&r.file)).filter_map(|t| serde_json::from_str(t).ok()).filter_map(clean).collect(),
        ..Default::default()
    }
}

pub fn short_hash(input: &str) -> String {
    key_of(input)
}

/// Where app icons are cached.
pub fn icon_dir() -> PathBuf {
    cache_dir().with_file_name("icons")
}

fn key_of(input: &str) -> String {
    // FNV-1a: a stable short name for the cache file.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in input.trim().as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Where the window keeps its data (Android has no fixed folder); pls uses the default.
pub fn set_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

fn cache_dir() -> PathBuf {
    let base = DIR.get().cloned();
    #[cfg(desktop)]
    let base = base.or_else(|| Some(crate::agents::mcp::data_dir()));
    base.unwrap_or_else(std::env::temp_dir).join("catalogs")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn read_cache(key: &str) -> Option<Cached> {
    serde_json::from_str(&std::fs::read_to_string(cache_dir().join(format!("{key}.json"))).ok()?).ok()
}

fn write_cache(key: &str, c: &Cached) {
    let dir = cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let tmp = dir.join(format!("{key}.json.tmp"));
    if std::fs::write(&tmp, serde_json::to_vec(c).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, dir.join(format!("{key}.json")));
    }
}

/// One catalog: the cache when it's under a day old (unless `force`), otherwise fetched
/// again; a failed fetch keeps the last good copy (or, for the official lists, the bundled
/// one) and reports the error.
async fn one(http: &reqwest::Client, input: &str, official: bool, force: bool) -> (String, Cached) {
    let key = if official { "official".to_string() } else { key_of(input) };
    let cached = read_cache(&key);
    if let Some(c) = &cached {
        if !force && now_ms().saturating_sub(c.fetched_at) < DAY_MS {
            return (key, c.clone());
        }
    }
    match fetch(http, input).await {
        Ok(mut c) => {
            c.url = input.to_string();
            c.fetched_at = now_ms();
            write_cache(&key, &c);
            (key, c)
        }
        Err(e) => {
            let mut c = cached.or_else(|| official.then(bundled)).unwrap_or_else(|| Cached { url: input.into(), name: input.into(), ..Default::default() });
            c.error = Some(e);
            (key, c)
        }
    }
}

/// Every catalog the user has turned on, official first, resolved for this system.
pub async fn load(http: &reqwest::Client, official: bool, custom: &[String], force: bool) -> Vec<Catalog> {
    let mut inputs: Vec<(String, bool)> = vec![];
    if official {
        inputs.push((OFFICIAL.into(), true));
    }
    for c in custom {
        if !c.trim().is_empty() && !inputs.iter().any(|(i, _)| i == c.trim()) {
            inputs.push((c.trim().to_string(), false));
        }
    }
    let got = futures_util::future::join_all(inputs.iter().map(|(i, o)| one(http, i, *o, force))).await;
    let os = crate::platform::current().os;
    let have = |p: &str| installed(p);
    got.into_iter()
        .zip(inputs)
        .map(|((key, c), (_, official))| Catalog {
            lists: c
                .lists
                .iter()
                .map(|l| List {
                    id: l.id.clone(),
                    name: l.name.clone(),
                    description: l.description.clone(),
                    icon: l.icon.clone(),
                    apps: l.apps.iter().map(|a| resolve(&key, &l.id, a, os, &have)).collect(),
                })
                .collect(),
            key,
            url: c.url,
            name: c.name,
            description: c.description,
            official,
            fetched_at: c.fetched_at,
            error: c.error,
        })
        .collect()
}

/// Whether any catalog is due a fetch (for the background loop).
pub fn stale(official: bool, custom: &[String]) -> bool {
    let mut keys: Vec<String> = custom.iter().map(|c| key_of(c)).collect();
    if official {
        keys.push("official".into());
    }
    keys.iter().any(|k| read_cache(k).is_none_or(|c| now_ms().saturating_sub(c.fetched_at) >= DAY_MS))
}

/// Checks a list someone wants to add, without saving it.
pub async fn probe(http: &reqwest::Client, input: &str) -> Result<(String, usize), String> {
    let c = fetch(http, input).await?;
    let n = c.lists.iter().map(|l| l.apps.len()).sum();
    if c.lists.is_empty() {
        return Err(c.error.unwrap_or_else(|| "It has no lists".into()));
    }
    Ok((c.name, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_lists_load() {
        let c = bundled();
        assert!(c.lists.len() >= 9, "every list in catalog/index.json is bundled");
        let idx: RawIndex = serde_json::from_str(BUNDLED[0].1).unwrap();
        for r in idx.lists {
            assert!(BUNDLED.iter().any(|(p, _)| *p == r.file), "{} is missing from BUNDLED", r.file);
        }
        let iokig = c.lists.iter().find(|l| l.id == "iokig").unwrap();
        assert!(iokig.apps.iter().any(|a| a.id == "pakyard" && a.launcher == Some(false)));
    }

    #[test]
    fn track_only_entries_stay_track_only() {
        let games = bundled().lists.into_iter().find(|l| l.id == "games").unwrap();
        let xmb = games.apps.iter().find(|a| a.id == "ztxmb").unwrap();
        let app = resolve("o", "games", xmb, Os::Linux, &|_| true);
        assert!(app.supported && app.options.unwrap().track_only);
        assert!(!resolve("o", "games", xmb, Os::Macos, &|_| true).supported);
    }

    #[test]
    fn routes_follow_the_system() {
        let c = bundled();
        let dev = c.lists.iter().find(|l| l.id == "dev").unwrap();
        let zed = dev.apps.iter().find(|a| a.id == "zed").unwrap();
        let all = |_: &str| true;
        let mac = resolve("o", "dev", zed, Os::Macos, &all);
        assert_eq!(mac.routes[0].kind, "brew");
        assert_eq!(resolve("o", "dev", zed, Os::Windows, &all).routes[0].kind, "winget");
        assert_eq!(resolve("o", "dev", zed, Os::Linux, &all).routes[0].kind, "flatpak");
        assert!(!resolve("o", "dev", zed, Os::Android, &all).supported);
        // Without Homebrew, a release comes first.
        let none = |p: &str| p != "brew";
        assert_eq!(resolve("o", "dev", zed, Os::Macos, &none).routes[0].kind, "release");
        // iokig's own apps: their release before a cask from the tap.
        let iokig = c.lists.iter().find(|l| l.id == "iokig").unwrap();
        let rb = iokig.apps.iter().find(|a| a.id == "rattleboard").unwrap();
        assert_eq!(resolve("o", "iokig", rb, Os::Macos, &all).routes[0].kind, "release");
        let rb_android = resolve("o", "iokig", rb, Os::Android, &all);
        assert!(rb_android.supported && rb_android.routes.iter().all(|r| r.kind != "release"));
        // Mobile games: not on desktop, but listed with their store pages.
        let vector = iokig.apps.iter().find(|a| a.id == "vector").unwrap();
        let v = resolve("o", "iokig", vector, Os::Macos, &all);
        assert!(!v.supported && v.platforms.contains(&"ios".to_string()));
        // LocalSend's release includes Android because the app says so.
        let util = c.lists.iter().find(|l| l.id == "utilities").unwrap();
        let ls = util.apps.iter().find(|a| a.id == "localsend").unwrap();
        assert_eq!(resolve("o", "utilities", ls, Os::Android, &all).routes[0].kind, "release");
        // Pakyard itself never goes in the launcher.
        let me = iokig.apps.iter().find(|a| a.id == "pakyard").unwrap();
        assert!(!resolve("o", "iokig", me, Os::Macos, &all).launcher);
    }

    #[test]
    fn unsafe_entries_are_dropped() {
        let l: RawList = serde_json::from_str(
            r#"{"id":"x","name":"X","apps":[
              {"id":"ok","name":"Ok","sources":{"brew":"jq","web":"https://ok.dev","release":"a/b"}},
              {"id":"bad","name":"Bad","sources":{"brew":"--force evil","web":"javascript:alert(1)","release":"a/b/../c","mystery":"x"}},
              {"id":"../x","name":"Path","sources":{"brew":"jq"}}
            ]}"#,
        )
        .unwrap();
        let l = clean(l).unwrap();
        assert_eq!(l.apps.len(), 1);
        assert_eq!(l.apps[0].sources.len(), 3);
    }

    #[test]
    fn exports_become_lists() {
        let j = r#"{"apps":[
            {"id":"com.example.app","url":"https://github.com/owner/example","name":"Example","additionalSettings":"{\"includePrereleases\":true}"},
            {"id":"b","url":"https://codeberg.org/c/d","name":"D"},
            {"id":"org.fdroid.thing","url":"https://f-droid.org/packages/org.fdroid.thing","name":"Thing"}],
            "settings":{"token":"secret"}}"#;
        let Ok(Parsed::List(l)) = parse_text(j, "https://x.dev/my-apps.json?raw=1") else { panic!("not a list") };
        assert_eq!(l.name, "my-apps");
        assert_eq!(l.apps.len(), 3);
        assert_eq!(l.apps[0].id, "owner_example");
        assert_eq!(l.apps[0].sources["repo"].id(), "https://github.com/owner/example");
        assert!(l.apps[0].options.as_ref().unwrap().prereleases);
        assert_eq!(l.apps[1].sources["repo"].id(), "https://codeberg.org/c/d");
        assert_eq!(l.apps[2].sources["repo"].id(), "https://f-droid.org/packages/org.fdroid.thing");
        assert!(resolve("k", "l", &l.apps[2], Os::Android, &|_| true).supported);
        assert!(!resolve("k", "l", &l.apps[2], Os::Macos, &|_| true).supported, "F-Droid's apps are for Android");
        let saved = serde_json::to_string(&l).unwrap();
        assert!(!saved.contains("secret"));
        // The saved copy reads back as an ordinary list.
        assert!(matches!(parse_text(&saved, "/x/saved.json"), Ok(Parsed::List(b)) if b.name == "my-apps" && b.apps.len() == 3 && b.apps[0].options.as_ref().unwrap().prereleases));
        let app = resolve("k", "l", &l.apps[0], Os::Macos, &|_| true);
        assert!(app.supported && app.routes[0].kind == "repo" && app.routes[0].action == "install");
    }

    #[test]
    fn links_become_lists_but_junk_does_not() {
        assert!(matches!(parse_text("# mine\nhttps://github.com/a/b\nc/d\n", "/tmp/picks.txt"), Ok(Parsed::List(l)) if l.apps.len() == 2 && l.name == "picks"));
        assert!(parse_text("<!doctype html>", "x").is_err());
        assert!(parse_text("404: Not Found", "x").is_err());
        assert!(parse_text("{\"apps\": [", "x").is_err());
        assert!(matches!(parse_text(BUNDLED[0].1, "x"), Ok(Parsed::Index(_))));
    }

    #[test]
    fn needs_a_newer_macos() {
        assert_eq!(needs_newer(Some("27"), Some("26.7.4")).as_deref(), Some("macOS 27"));
        assert_eq!(needs_newer(Some("27"), Some("27.0")), None);
        assert_eq!(needs_newer(Some("27"), Some("27.3.1")), None);
        assert_eq!(needs_newer(None, Some("11.0")), None);
        assert_eq!(needs_newer(Some("27"), None), None, "unknown: let it through");
        let l: RawList = serde_json::from_str(include_str!("../../catalog/lists/iokig.json")).unwrap();
        let l = clean(l).unwrap();
        assert_eq!(l.apps.iter().find(|a| a.id == "undernotch").unwrap().min_macos.as_deref(), Some("27"));
    }

    #[test]
    fn places() {
        assert!(matches!(place("someone/lists"), Ok(Place::Web(u)) if u[0].contains("raw.githubusercontent.com/someone/lists/HEAD/catalog/index.json")));
        assert!(matches!(place("https://x.dev/index.json"), Ok(Place::Web(_))));
        assert!(matches!(place("/tmp/lists"), Ok(Place::Local(_))));
        assert!(place("http://x.dev").is_err());
        assert!(place("not a thing").is_err());
    }
}
