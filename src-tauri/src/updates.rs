//! Pakyard's own updates, the same way the other iokig apps do them: Pakyard asks GitHub for
//! the latest release about 30 s after launch and then once a day (Settings can turn that
//! off), and when there's a newer one the tray menu and Settings say so. Nothing is downloaded or installed until
//! the user presses "Update and restart" in Settings.
//!
//! Installing goes through Tauri's updater: it reads `latest.json` from the latest release
//! (written by the release workflow), downloads this platform's bundle, checks its signature
//! against the public key in tauri.conf.json, replaces this copy and restarts. Copies something
//! else manages update their own way (`how`): the Homebrew cask with `brew upgrade`, and a .deb
//! (or a debug build) from the release page. Homebrew replaces the app while it runs, so a newer copy
//! on disk (`waiting`) gets a Restart button.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "slastrina/pakyard";
const LATEST: &str = "https://api.github.com/repos/slastrina/pakyard/releases/latest";
const RECENT: &str = "https://api.github.com/repos/slastrina/pakyard/releases?per_page=30";
pub const RELEASES: &str = "https://github.com/slastrina/pakyard/releases/latest";
/// Where every release's notes stop and its download instructions start.
const NOTES_END: &str = "Download the installer for your platform below.";
/// Automatic checks: once a day, and never within 12 hours of the last one, even across
/// restarts.
const EVERY_MS: u64 = 24 * 3600 * 1000;
const MIN_GAP_MS: u64 = 12 * 3600 * 1000;

// ------------------------------------------------------------------ versions

/// major.minor.patch with an optional pre-release tag, which sorts before its release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    nums: [u64; 3],
    pre: Option<String>,
}

impl Version {
    /// "v0.4.2", "0.4.2", "0.5", "1.0.0-rc.1" or "1.2.3+build"; None for anything else.
    pub fn parse(tag: &str) -> Option<Self> {
        let t = tag.trim();
        let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
        let t = t.split('+').next()?;
        let (core, pre) = match t.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
            Some(_) => return None,
            None => (t, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        let mut nums = [0u64; 3];
        for (i, p) in parts.iter().enumerate() {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            nums[i] = p.parse().ok()?;
        }
        Some(Self { nums, pre })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c] = self.nums;
        write!(f, "{a}.{b}.{c}")?;
        if let Some(p) = &self.pre {
            write!(f, "-{p}")?;
        }
        Ok(())
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.nums.cmp(&other.nums).then_with(|| match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => a.cmp(b),
        })
    }
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!((Version::parse(latest), Version::parse(current)), (Some(l), Some(c)) if l > c)
}

pub fn should_check(last_ms: u64, now_ms: u64, at_launch: bool) -> bool {
    let gap = if at_launch { MIN_GAP_MS } else { EVERY_MS };
    last_ms == 0 || now_ms < last_ms || now_ms - last_ms >= gap
}

/// The only pages an update link may open: https://github.com/slastrina/pakyard/...
pub fn is_release_url(u: &str) -> bool {
    let Ok(url) = url::Url::parse(u) else { return false };
    url.scheme() == "https"
        && url.host_str() == Some("github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && (url.path() == format!("/{REPO}") || url.path().starts_with(&format!("/{REPO}/")))
}

// -------------------------------------------------------------------- GitHub

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
    /// A newer version without a build for this system.
    pub ahead: Option<String>,
}

/// One release's notes, for Settings → Updates.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notes {
    pub version: String,
    pub date: String,
    pub notes: String,
    pub url: String,
}

fn notes_of(body: &str) -> String {
    let body = body.replace("\r\n", "\n");
    let mut n = body.split(NOTES_END).next().unwrap_or("").trim();
    if let Some(rest) = n.strip_prefix("## What's new") {
        n = rest.trim_start();
    }
    n.trim().to_string()
}

fn parse_release(body: &[u8]) -> Result<Release, String> {
    let r: GhRelease = serde_json::from_slice(body).map_err(|_| "GitHub's answer wasn't understood".to_string())?;
    if r.draft || r.prerelease {
        return Err("No published release".into());
    }
    let v = Version::parse(&r.tag_name).ok_or_else(|| format!("Unrecognised release tag {:?}", r.tag_name))?;
    let url = if is_release_url(&r.html_url) { r.html_url } else { RELEASES.into() };
    Ok(Release { version: v.to_string(), url, ahead: None })
}

/// The newest release with a build for `p`. Phones ask this way: a release can come out for
/// computers first, and there's no point saying it's out for Android until it is.
fn parse_newest_for(p: crate::platform::Platform, body: &[u8]) -> Result<Release, String> {
    let list: Vec<GhRelease> = serde_json::from_slice(body).map_err(|_| "GitHub's answer wasn't understood".to_string())?;
    let mut out: Vec<(Version, bool, String)> = list
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let assets: Vec<_> = r.assets.into_iter().map(|a| crate::sources::Asset { name: a.name, url: String::new(), size: 0, sha256: None }).collect();
            let fits = !crate::assets::rank(p, &assets, None).is_empty();
            let url = if is_release_url(&r.html_url) { r.html_url } else { RELEASES.into() };
            Some((Version::parse(&r.tag_name)?, fits, url))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    let newest = out.first().ok_or("No published release")?.0.clone();
    let (v, _, url) = out.into_iter().find(|r| r.1).ok_or("No release has a build for this device")?;
    Ok(Release { ahead: (newest > v).then(|| newest.to_string()), version: v.to_string(), url })
}

fn parse_since(body: &[u8], current: &str) -> Result<Vec<Notes>, String> {
    let list: Vec<GhRelease> = serde_json::from_slice(body).map_err(|_| "GitHub's answer wasn't understood".to_string())?;
    let mut out: Vec<(Version, Notes)> = list
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease && is_newer(&r.tag_name, current))
        .filter_map(|r| {
            let v = Version::parse(&r.tag_name)?;
            let url = if is_release_url(&r.html_url) { r.html_url } else { RELEASES.into() };
            let date = r.published_at.unwrap_or_default().chars().take(10).collect();
            Some((v.clone(), Notes { version: v.to_string(), date, notes: notes_of(r.body.as_deref().unwrap_or("")), url }))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(out.into_iter().map(|(_, n)| n).collect())
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("Pakyard/", env!("CARGO_PKG_VERSION"), " (+https://github.com/slastrina/pakyard)"))
        .build()
        .expect("http client")
}

async fn get(url: &str) -> Result<Vec<u8>, String> {
    let res = client()
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| if e.is_timeout() { "Timed out after 10 s".to_string() } else if e.is_connect() { "No connection to GitHub".into() } else { "Network error".into() })?;
    match res.status().as_u16() {
        200 => {}
        404 => return Err("No published release yet".into()),
        403 | 429 => return Err("GitHub is rate-limiting requests; try again later".into()),
        s => return Err(format!("GitHub answered HTTP {s}")),
    }
    res.bytes().await.map(|b| b.to_vec()).map_err(|_| "Network error".into())
}

// ---------------------------------------------------------------- the app's side

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Debug builds only: PAKYARD_UPDATE_FAKE_LATEST=9.9.9 pretends GitHub answered that.
fn fake_latest() -> Option<Release> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let v = Version::parse(&std::env::var("PAKYARD_UPDATE_FAKE_LATEST").ok()?)?;
    Some(Release { version: v.to_string(), url: RELEASES.into(), ahead: None })
}

/// Asks GitHub, remembers the answer in settings and tells the windows.
async fn check(app: &AppHandle) -> Result<Release, String> {
    let r = match fake_latest() {
        Some(r) => r,
        None if cfg!(mobile) => parse_newest_for(crate::platform::current(), &get(RECENT).await?)?,
        None => parse_release(&get(LATEST).await?)?,
    };
    crate::with_settings(app, |s| {
        s.update_last_check = now_ms();
        s.update_latest = r.version.clone();
        s.update_url = r.url.clone();
        s.update_ahead = r.ahead.clone().unwrap_or_default();
    })
    .await;
    crate::refresh_tray(app).await;
    let _ = app.emit("self-update", ());
    Ok(r)
}

/// The newest published version, for pls (no AppHandle there).
pub async fn latest() -> Result<String, String> {
    if let Some(r) = fake_latest() {
        return Ok(r.version);
    }
    Ok(parse_release(&get(LATEST).await?)?.version)
}

/// Automatic checks: about 30 s after launch, then once a day while the setting is on.
pub async fn run(app: AppHandle) {
    if cfg!(feature = "store") {
        return; // the store updates store builds
    }
    tokio::time::sleep(Duration::from_secs(30)).await;
    let mut at_launch = true;
    loop {
        let (on, last) = crate::read_settings(&app, |s| (s.update_check, s.update_last_check)).await;
        if on && should_check(last, now_ms(), at_launch) {
            // Automatic checks fail quietly; the next tick tries again.
            let _ = check(&app).await;
        }
        at_launch = false;
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    current: &'static str,
    latest: String,
    newer: bool,
}

/// Settings → "Check for updates": checks now, whatever the setting.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<Checked, String> {
    let r = check(&app).await?;
    Ok(Checked { current: CURRENT, newer: is_newer(&r.version, CURRENT), latest: r.version })
}

/// The notes of every release since this one, newest first.
#[tauri::command]
pub async fn update_notes() -> Result<Vec<Notes>, String> {
    let since = if fake_latest().is_some() { "0.0.1" } else { CURRENT };
    parse_since(&get(RECENT).await?, since)
}

/// Every recent release's notes, newest first, for the version history (window and pls).
pub async fn history() -> Result<Vec<Notes>, String> {
    parse_since(&get(RECENT).await?, "0.0.0")
}

#[tauri::command]
pub async fn release_history() -> Result<Vec<Notes>, String> {
    history().await
}

/// How this copy updates: "install" (in place), "homebrew" (`brew upgrade --cask pakyard`) or
/// "download" (from the release page: a .deb, which apt manages, or a debug build).
pub fn how() -> &'static str {
    if cfg!(feature = "store") {
        "store"
    } else if cfg!(mobile) {
        "download"
    } else if cfg!(debug_assertions) && std::env::var("PAKYARD_UPDATE_TEST").as_deref() != Ok("1") {
        "download"
    } else if from_homebrew() {
        "homebrew"
    } else if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_none() {
        "download"
    } else {
        "install"
    }
}

/// Whether this copy came from the Homebrew cask (its record is in the Caskroom).
pub fn from_homebrew() -> bool {
    static BREW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *BREW.get_or_init(|| {
        cfg!(target_os = "macos") && ["/opt/homebrew/Caskroom/pakyard", "/usr/local/Caskroom/pakyard"].iter().any(|p| std::path::Path::new(p).is_dir())
    })
}

/// The version in an app bundle's Info.plist.
#[cfg(any(target_os = "macos", test))]
fn plist_version(plist: &str) -> Option<String> {
    let after = plist.split("<key>CFBundleShortVersionString</key>").nth(1)?;
    let v = after.split("<string>").nth(1)?.split("</string>").next()?.trim();
    Version::parse(v).map(|_| v.to_string())
}

/// A newer Pakyard already installed over this running one: Homebrew replaces the app without
/// quitting it, so the old version runs on until it's restarted.
pub fn waiting() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe().ok()?;
        // Pakyard.app/Contents/MacOS/pakyard
        let plist = std::fs::read_to_string(exe.parent()?.parent()?.join("Info.plist")).ok()?;
        return plist_version(&plist).filter(|v| is_newer(v, CURRENT));
    }
    #[allow(unreachable_code)]
    None
}

/// Restarts into the version `waiting` found.
#[tauri::command]
pub async fn restart_updated(app: AppHandle) -> Result<(), String> {
    if waiting().is_none() {
        return Err("There's no newer version installed to restart into.".into());
    }
    app.restart();
}

/// "Update and restart": downloads the latest release for this platform, checks its
/// signature, installs it over this copy and restarts. Progress goes to the settings window
/// as `update-progress` events { got, total }.
#[cfg(any(mobile, feature = "store"))]
#[tauri::command]
pub async fn install_update(_app: AppHandle) -> Result<(), String> {
    Err("This copy updates through its store or the release page.".into())
}

#[cfg(all(desktop, not(feature = "store")))]
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    if how() != "install" {
        return Err("This copy of Pakyard can't update itself; download the new version instead.".into());
    }
    let found = app
        .updater()
        .map_err(|e| format!("Updates aren't set up in this build ({e})"))?
        .check()
        .await
        .map_err(|e| format!("Couldn't check for the update: {e}"))?;
    let Some(up) = found else { return Err("You're already up to date.".into()) };
    let (a, mut got) = (app.clone(), 0usize);
    up.download_and_install(
        move |n, total| {
            got += n;
            let _ = a.emit("update-progress", serde_json::json!({ "got": got, "total": total }));
        },
        || {},
    )
    .await
    .map_err(|e| format!("Couldn't install the update: {e}"))?;
    let _ = app.emit("update-progress", serde_json::json!({ "installed": true }));
    tokio::time::sleep(Duration::from_millis(800)).await;
    app.restart();
}

/// Opens a release page: only ever under github.com/slastrina/pakyard.
#[tauri::command]
pub async fn open_update(app: AppHandle, url: Option<String>) {
    use tauri_plugin_opener::OpenerExt;
    let url = match url {
        Some(u) => u,
        None => crate::read_settings(&app, |s| s.update_url.clone()).await,
    };
    let url = if is_release_url(&url) { url } else { RELEASES.to_string() };
    let _ = app.opener().open_url(url, None::<&str>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phones_wait_for_an_android_build() {
        use crate::platform::{Arch, Os, Platform};
        let phone = Platform { os: Os::Android, arch: Arch::Aarch64 };
        let body = br#"[
            {"tag_name":"v0.5.1","html_url":"https://github.com/slastrina/pakyard/releases/tag/v0.5.1","assets":[{"name":"Pakyard_0.5.1_universal.dmg"},{"name":"Pakyard_0.5.1_amd64.deb"}]},
            {"tag_name":"v0.5.0","html_url":"https://github.com/slastrina/pakyard/releases/tag/v0.5.0","assets":[{"name":"Pakyard_0.5.0_android.apk"}]}]"#;
        let r = parse_newest_for(phone, body).unwrap();
        assert_eq!((r.version.as_str(), r.ahead.as_deref()), ("0.5.0", Some("0.5.1")));
        assert!(r.url.ends_with("/v0.5.0"));
        let mac = parse_newest_for(Platform { os: Os::Macos, arch: Arch::Aarch64 }, body).unwrap();
        assert_eq!((mac.version.as_str(), mac.ahead), ("0.5.1", None));
    }

    #[test]
    fn reads_the_installed_version() {
        let p = "<dict><key>CFBundleName</key><string>Pakyard</string>\n<key>CFBundleShortVersionString</key>\n\t<string>0.5.1</string></dict>";
        assert_eq!(plist_version(p).as_deref(), Some("0.5.1"));
        assert_eq!(plist_version("<dict></dict>"), None);
        assert_eq!(plist_version("bplist00"), None);
    }

    #[test]
    fn versions() {
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("0.2.0", "0.2.0-beta.1"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn only_our_release_pages() {
        assert!(is_release_url("https://github.com/slastrina/pakyard/releases/tag/v0.2.0"));
        assert!(!is_release_url("https://github.com/slastrina/pakyarder/releases"));
        assert!(!is_release_url("http://github.com/slastrina/pakyard"));
        assert!(!is_release_url("https://evil.example/slastrina/pakyard"));
    }

    #[test]
    fn release_and_notes() {
        let r = parse_release(br#"{"tag_name":"v0.3.0","html_url":"https://github.com/slastrina/pakyard/releases/tag/v0.3.0"}"#).unwrap();
        assert_eq!(r.version, "0.3.0");
        let list = br###"[{"tag_name":"v0.3.0","body":"## What's new\n- Zip disks\n\nDownload the installer for your platform below.\n..."},{"tag_name":"v0.1.0","body":"old"}]"###;
        let n = parse_since(list, "0.2.0").unwrap();
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].notes, "- Zip disks");
    }
}
