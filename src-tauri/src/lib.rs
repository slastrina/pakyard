//! Pakyard: one window for every app and package on the machine.
//!
//! - **Apps** are tracked from GitHub, GitLab and Forgejo releases: Pakyard picks the
//!   asset that installs here, downloads it and installs it the native way.
//! - **Package managers** found on the machine (Homebrew, winget, apt, npm, pip, …) get a
//!   common view: installed, updates, search, install/remove/upgrade.
//! - **Projects** are folders whose own packages (npm, pnpm, Yarn, pip venvs, Poetry, uv)
//!   are managed in place.

#[cfg(desktop)]
mod agents;
mod assets;
mod catalog;
#[cfg(desktop)]
mod cleanup;
#[cfg(desktop)]
mod cli;
#[cfg(desktop)]
mod desktop;
mod exec;
mod history;
mod import;
mod install;
#[cfg(desktop)]
mod launch;
#[cfg(desktop)]
mod popover;
mod managers;
mod permissions;
mod platform;
mod rattleboard;
mod security;
mod setup;
#[cfg(desktop)]
mod shortcuts;
mod sources;
mod store;
mod updates;
mod version;

use managers::{Package, Scope};
use serde::{Deserialize, Serialize};
use sources::{Release, Repo, Tokens};
use std::path::PathBuf;
use std::sync::Arc;
use store::{AppOptions, Settings, Store, TrackedApp, Workspace};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex;

type Res<T> = Result<T, String>;

pub(crate) const EDITION: &str = if cfg!(feature = "store") { "store" } else { "full" };

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(crate) struct AppState {
    store: Mutex<Store>,
    http: reqwest::Client,
    /// Pakyard was opened (its window shown, or brought back on Android).
    opened: tokio::sync::Notify,
}

type St<'a> = State<'a, Arc<AppState>>;

impl AppState {
    async fn tokens(&self) -> Tokens {
        let s = &self.store.lock().await.data.settings;
        let github = s.github_token.clone().filter(|t| !t.is_empty()).or_else(gh_cli_token);
        Tokens { github, gitlab: s.gitlab_token.clone(), hosts: s.host_tokens.clone() }
    }
    async fn save(&self) -> Res<()> {
        self.store.lock().await.save().map_err(err)
    }
}

/// Without a token of its own, Pakyard borrows the GitHub CLI's login (if `gh` is signed in),
/// which lifts GitHub's limit from 60 to 5,000 checks an hour. Asked once per run.
pub(crate) fn gh_cli_token() -> Option<String> {
    static TOKEN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    TOKEN
        .get_or_init(|| {
            if cfg!(any(mobile, feature = "store")) {
                return None;
            }
            let gh = platform::find_program("gh")?;
            let out = std::process::Command::new(gh)
                .args(["auth", "token", "--hostname", "github.com"])
                .env("PATH", platform::search_path())
                .output()
                .ok()?;
            let t = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (out.status.success() && !t.is_empty()).then_some(t)
        })
        .clone()
}

// ── Snapshot ────────────────────────────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    platform: platform::Platform,
    /// "full" (GitHub releases, Homebrew) or "store" (Mac App Store, Google Play): the store
    /// edition tracks releases and opens downloads, but installs nothing itself.
    edition: &'static str,
    version: &'static str,
    apps: Vec<AppView>,
    workspaces: Vec<Workspace>,
    settings: Settings,
}

/// A tracked app plus what the window needs to show it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppView {
    #[serde(flatten)]
    app: TrackedApp,
    update_available: bool,
    /// Why a newer release isn't offered: "hold", "skip", or nothing.
    held: Option<&'static str>,
    /// Its updates can install without anyone clicking anything.
    can_auto: bool,
    /// The version the last update replaced, if that copy is still here to go back to.
    back_to: Option<String>,
    /// The asset Pakyard would install, best first.
    candidates: Vec<assets_view::Candidate>,
}

mod assets_view {
    use serde::Serialize;
    #[derive(Serialize, Clone)]
    #[serde(rename_all = "camelCase")]
    pub struct Candidate {
        pub name: String,
        pub size: u64,
        pub score: i32,
    }
}

fn view(app: &TrackedApp) -> AppView {
    let p = platform::current();
    let candidates: Vec<assets_view::Candidate> = app
        .latest
        .as_ref()
        .map(|r| {
            assets::rank(p, &r.assets, app.options.asset_filter.as_deref())
                .into_iter()
                .map(|(a, score)| assets_view::Candidate { name: a.name, size: a.size, score })
                .collect()
        })
        .unwrap_or_default();
    let newer = match (&app.latest, &app.installed_version) {
        (Some(l), Some(i)) => version::is_newer(&l.version, i),
        _ => false,
    };
    let held = app.held().filter(|h| newer || *h == "hold");
    let can_auto = !cfg!(feature = "store") && !app.options.track_only && candidates.first().is_some_and(|c| install::silent(&c.name));
    let back_to = app.previous.as_ref().filter(|p| std::path::Path::new(&p.path).exists()).map(|p| p.version.clone());
    AppView { app: app.clone(), update_available: newer && held.is_none(), held, can_auto, back_to, candidates }
}

#[tauri::command]
async fn snapshot(state: St<'_>) -> Res<Snapshot> {
    let s = state.store.lock().await;
    Ok(Snapshot {
        platform: platform::current(),
        edition: EDITION,
        version: env!("CARGO_PKG_VERSION"),
        apps: s.data.apps.iter().map(view).collect(),
        workspaces: s.data.workspaces.clone(),
        settings: s.data.settings.clone(),
    })
}

// ── Apps from releases ──────────────────────────────────────────────────────────────

pub(crate) fn newest_release(releases: &[Release], prereleases: bool) -> Option<Release> {
    releases
        .iter()
        .filter(|r| prereleases || !r.prerelease)
        .max_by(|a, b| version::compare(&a.version, &b.version).then_with(|| a.published_at.cmp(&b.published_at)))
        .cloned()
}

/// The release to offer on `p`: the newest with a download for it, and the version of a newer
/// one without (not built for it, or not yet). When no release has one, or the app is only
/// tracked, that's simply the newest.
pub(crate) fn offered(p: platform::Platform, releases: &[Release], o: &AppOptions) -> (Option<Release>, Option<String>) {
    let newest = newest_release(releases, o.prereleases);
    if o.track_only {
        return (newest, None);
    }
    let fits: Vec<Release> = releases.iter().filter(|r| !assets::rank(p, &r.assets, o.asset_filter.as_deref()).is_empty()).cloned().collect();
    match (newest, newest_release(&fits, o.prereleases)) {
        (Some(n), Some(f)) => {
            let ahead = version::is_newer(&n.version, &f.version).then_some(n.version);
            (Some(f), ahead)
        }
        (n, _) => (n, None),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    repo: Repo,
    name: String,
    latest: Option<Release>,
    ahead: Option<String>,
    candidates: Vec<assets_view::Candidate>,
    release_count: usize,
    already_tracked: bool,
}

#[tauri::command]
async fn app_preview(state: St<'_>, url: String, prereleases: bool) -> Res<Preview> {
    let repo = sources::parse(&url).map_err(err)?;
    let releases = sources::releases(&state.http, &repo, &state.tokens().await).await.map_err(err)?;
    let (latest, ahead) = offered(platform::current(), &releases, &AppOptions { prereleases, ..Default::default() });
    let candidates = latest
        .as_ref()
        .map(|r| {
            assets::rank(platform::current(), &r.assets, None)
                .into_iter()
                .map(|(a, score)| assets_view::Candidate { name: a.name, size: a.size, score })
                .collect()
        })
        .unwrap_or_default();
    let already_tracked = state.store.lock().await.data.apps.iter().any(|a| a.repo == repo);
    Ok(Preview { name: repo.name().to_string(), repo, latest, ahead, candidates, release_count: releases.len(), already_tracked })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddApp {
    url: String,
    name: Option<String>,
    installed_version: Option<String>,
    #[serde(default)]
    options: AppOptions,
}

#[tauri::command]
async fn app_add(handle: AppHandle, state: St<'_>, app: AddApp) -> Res<AppView> {
    let repo = sources::parse(&app.url).map_err(err)?;
    {
        let s = state.store.lock().await;
        if s.data.apps.iter().any(|a| a.repo == repo) {
            return Err(format!("{} is already in your yard", repo.path));
        }
    }
    let mut options = app.options;
    package_of(&repo, &mut options);
    let mut tracked = TrackedApp {
        id: store::new_id(),
        name: app.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| repo.name().to_string()),
        repo,
        installed_version: app.installed_version.filter(|v| !v.trim().is_empty()),
        latest: None,
        ahead: None,
        options,
        last_checked: None,
        last_error: None,
        installed_path: None,
        added_at: store::now(),
        previous: None,
    };
    check_one(&state, &mut tracked).await;
    // On the phone already? Then say which version.
    if tracked.options.android_package.is_some() {
        sync_android_versions(&handle, std::slice::from_mut(&mut tracked));
    }
    let v = view(&tracked);
    state.store.lock().await.data.apps.push(tracked);
    state.save().await?;
    Ok(v)
}

/// F-Droid's links are the package name itself, so the installed version can be read at once.
fn package_of(repo: &Repo, options: &mut AppOptions) {
    if repo.kind == sources::SourceKind::Fdroid && options.android_package.is_none() {
        options.android_package = Some(repo.path.clone());
    }
}

// ── Apps already on the phone (Android) ─────────────────────────────────────────────

/// An app installed on this phone, and how Pakyard could follow it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PhoneApp {
    #[serde(flatten)]
    app: tauri_plugin_apk::InstalledApp,
    /// "fdroid" (an F-Droid client installed it), "play", or "other".
    from: &'static str,
    tracked: bool,
    /// Its release page, for apps in Pakyard's own lists: known without asking anyone.
    known: Option<String>,
}

/// Where an app came from, by the store that installed it.
fn installer_kind(installer: &str) -> &'static str {
    match installer {
        "com.android.vending" => "play",
        "org.fdroid.fdroid" | "org.fdroid.basic" | "org.fdroid.fdroid.privileged" | "com.looker.droidify" | "com.machiav3lli.fdroid" | "nya.kitsunyan.foxydroid" | "eu.bubu1.fdroidclassic" | "in.sunilpaulmathew.izzyondroid" => "fdroid",
        _ => "other",
    }
}

/// The apps on this phone (not the system's own). Reads only the phone: nothing is sent.
#[tauri::command]
async fn phone_apps(handle: AppHandle, state: St<'_>) -> Res<Vec<PhoneApp>> {
    use tauri_plugin_apk::ApkExt;
    let installed = handle.apk().installed_apps().map_err(err)?;
    let (official, custom, tracked) = {
        let s = state.store.lock().await;
        (s.data.settings.catalogs_official, s.data.settings.catalogs.clone(), s.data.apps.clone())
    };
    let known = known_packages(&catalog::load(&state.http, official, &custom, false).await);
    let mine: std::collections::HashSet<&str> = tracked.iter().filter_map(|a| a.options.android_package.as_deref()).collect();
    let me = &handle.config().identifier;
    Ok(installed
        .into_iter()
        .filter(|a| &a.package_name != me)
        .map(|a| PhoneApp {
            from: installer_kind(&a.installer),
            tracked: mine.contains(a.package_name.as_str()),
            known: known.get(&a.package_name).cloned(),
            app: a,
        })
        .collect())
}

/// Android package → release page, for the listed apps that have both.
fn known_packages(catalogs: &[catalog::Catalog]) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for a in catalogs.iter().flat_map(|c| &c.lists).flat_map(|l| &l.apps) {
        let id = |kind: &str| a.routes.iter().find(|r| r.kind == kind).map(|r| r.id.clone());
        if let (Some(package), Some(repo)) = (id("play"), id("release")) {
            out.insert(package, format!("https://github.com/{repo}"));
        }
    }
    out
}

#[derive(Serialize)]
struct Found {
    url: String,
    label: String,
}

/// Where one app can be followed: asks F-Droid and IzzyOnDroid about its package name (so
/// only for an app the user asked about), and its page there for the developer's releases.
/// The likeliest to match the installed copy comes first: Android only updates an app with
/// one signed by the same people.
#[tauri::command]
async fn phone_find(state: St<'_>, package: String, version_code: u64, from: String) -> Res<Vec<Found>> {
    if !sources::is_package(&package) {
        return Err("That isn't a package name".into());
    }
    let (fd, izzy) = tokio::join!(
        sources::fdroid_package(&state.http, sources::FDROID, &package),
        sources::fdroid_package(&state.http, sources::IZZY, &package)
    );
    if let (Err(e), Err(_)) = (&fd, &izzy) {
        return Err(e.to_string());
    }
    // (has this exact build, host): the store that has it is where it came from.
    let mut stores: Vec<(bool, &str)> = [(fd, sources::FDROID), (izzy, sources::IZZY)]
        .into_iter()
        .filter_map(|(r, host)| Some((r.ok()??.has_code(version_code), host)))
        .collect();
    stores.sort_by_key(|(has, _)| !has);
    let mut out: Vec<Found> = stores
        .iter()
        .map(|(_, host)| {
            let repo = Repo { kind: sources::SourceKind::Fdroid, host: host.to_string(), path: package.clone() };
            Found { url: repo.web_url(), label: if *host == sources::IZZY { "IzzyOnDroid".into() } else { "F-Droid".into() } }
        })
        .collect();
    if from != "fdroid" {
        if let Some((_, host)) = stores.first() {
            let link = sources::fdroid_page(&state.http, host, &package).await.ok().and_then(|p| sources::fdroid_source_link(&p));
            if let Some(repo) = link.and_then(|l| sources::parse(&l).ok()) {
                let has_apk = match sources::releases(&state.http, &repo, &state.tokens().await).await {
                    Ok(r) => r.iter().any(|x| x.assets.iter().any(|a| a.name.to_ascii_lowercase().ends_with(".apk"))),
                    // Can't tell just now: still offer it.
                    Err(e) => e.to_string().contains("rate-limiting"),
                };
                if has_apk {
                    let label = format!("{} on {}", repo.path, if repo.host == "github.com" { "GitHub" } else { &repo.host });
                    out.insert(0, Found { url: repo.web_url(), label });
                }
            }
        }
    }
    Ok(out)
}

/// Discover's F-Droid search (Android).
#[tauri::command]
async fn fdroid_search(state: St<'_>, q: String) -> Res<Vec<sources::FdFound>> {
    sources::fdroid_search(&state.http, q.trim()).await.map_err(err)
}

/// Opens Google Play's own list of updates, or one app's page there.
#[tauri::command]
async fn play_open(handle: AppHandle, package: Option<String>) -> Res<()> {
    use tauri_plugin_apk::ApkExt;
    handle.apk().open_play(package.as_deref()).map_err(err)
}

async fn check_one(state: &AppState, app: &mut TrackedApp) {
    let _ = check_one_limited(state, app).await;
}

/// Checks one app. A host that's rate-limiting isn't an error about the app: what it knew
/// stays as it was, and the caller learns the host so it can stop asking it.
async fn check_one_limited(state: &AppState, app: &mut TrackedApp) -> Option<String> {
    match sources::releases(&state.http, &app.repo, &state.tokens().await).await {
        Ok(rel) => {
            (app.latest, app.ahead) = offered(platform::current(), &rel, &app.options);
            app.last_error = None;
        }
        Err(e) if e.to_string().contains("rate-limiting") => return Some(app.repo.host.clone()),
        Err(e) => app.last_error = Some(e.to_string()),
    }
    app.last_checked = Some(store::now());
    None
}

/// Read installed versions straight from Android for apps Pakyard installed before.
#[allow(unused_variables)]
fn sync_android_versions(handle: &AppHandle, apps: &mut [TrackedApp]) {
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        for a in apps.iter_mut() {
            if let Some(pkg) = &a.options.android_package {
                if let Ok(info) = handle.apk().package_info(pkg) {
                    a.installed_version = if info.installed { info.version_name } else { None };
                }
            }
        }
    }
}

#[tauri::command]
async fn apps_check(handle: AppHandle, state: St<'_>, ids: Option<Vec<String>>) -> Res<Vec<AppView>> {
    merge_inbox(&handle, &state).await;
    check_apps(&handle, &state, ids).await
}

async fn check_apps(handle: &AppHandle, state: &AppState, ids: Option<Vec<String>>) -> Res<Vec<AppView>> {
    Ok(check_apps_limited(handle, state, ids).await?.0)
}

/// The checked apps, and the hosts that were limiting requests with how many apps they left
/// unchecked.
async fn check_apps_limited(handle: &AppHandle, state: &AppState, ids: Option<Vec<String>>) -> Res<(Vec<AppView>, std::collections::BTreeMap<String, usize>)> {
    let mut apps: Vec<TrackedApp> = {
        let s = state.store.lock().await;
        s.data.apps.iter().filter(|a| ids.as_ref().is_none_or(|ids| ids.contains(&a.id))).cloned().collect()
    };
    // Once a host says it's rate-limiting, the rest of its apps wait for the next check.
    let limited = std::sync::Mutex::new(std::collections::BTreeMap::<String, usize>::new());
    let limited_ref = &limited;
    let checked: Vec<TrackedApp> = futures_util::stream::iter(apps.drain(..))
        .map(|mut a| async move {
            let skip = limited_ref.lock().map(|l| l.contains_key(&a.repo.host)).unwrap_or(false);
            let hit = if skip { Some(a.repo.host.clone()) } else { check_one_limited(state, &mut a).await };
            if let Some(host) = hit {
                // Neither the limit nor an earlier failure to reach the host (it just answered)
                // is an error about this app.
                if a.last_error.as_deref().is_some_and(|x| x.contains("rate-limiting") || x.starts_with("Couldn't reach")) {
                    a.last_error = None;
                }
                if let Ok(mut l) = limited_ref.lock() {
                    *l.entry(host).or_default() += 1;
                }
            }
            a
        })
        .buffer_unordered(6)
        .collect()
        .await;
    let limited = limited.into_inner().unwrap_or_default();
    for (host, n) in &limited {
        let _ = handle.emit("rate-limited", serde_json::json!({ "host": host, "count": n, "help": token_help(state, host).await }));
    }
    let mut checked = checked;
    sync_android_versions(handle, &mut checked);
    let mut s = state.store.lock().await;
    for c in &checked {
        if let Some(a) = s.data.apps.iter_mut().find(|a| a.id == c.id) {
            a.latest = c.latest.clone();
            a.ahead = c.ahead.clone();
            a.last_checked = c.last_checked;
            a.last_error = c.last_error.clone();
            a.installed_version = c.installed_version.clone();
        }
    }
    s.save().map_err(err)?;
    push_widget(handle, &s.data.apps);
    Ok((s.data.apps.iter().map(view).collect(), limited))
}

/// A host's page on making an access token, for when it limits requests. None when a token is
/// in use already (another wouldn't help), or for a host whose page Pakyard doesn't know.
async fn token_help(state: &AppState, host: &str) -> Option<&'static str> {
    if state.tokens().await.has(host) {
        return None;
    }
    match host {
        "github.com" => Some("https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/creating-a-personal-access-token"),
        "gitlab.com" => Some("https://docs.gitlab.com/user/profile/personal_access_tokens/"),
        "codeberg.org" => Some("https://docs.codeberg.org/advanced/access-token/"),
        _ => None,
    }
}

/// Android: tell the home screen widget which apps have an update waiting.
fn push_widget(handle: &AppHandle, apps: &[TrackedApp]) {
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        let ids: Vec<String> = apps.iter().map(view).filter(|v| v.update_available).map(|v| v.app.id).collect();
        let _ = handle.apk().set_waiting(&ids);
    }
    let _ = (handle, apps);
}

/// Android: the window came back to the front.
#[tauri::command]
fn app_opened(state: St<'_>) {
    state.opened.notify_one();
}

/// Android: ask the launcher to put the widget on the home screen.
#[tauri::command]
async fn widget_add(handle: AppHandle) -> Res<bool> {
    use tauri_plugin_apk::ApkExt;
    handle.apk().add_widget().map_err(err)
}

use futures_util::StreamExt;

#[tauri::command]
async fn app_remove(state: St<'_>, id: String) -> Res<()> {
    state.store.lock().await.data.apps.retain(|a| a.id != id);
    state.save().await
}

/// How an app from releases gets uninstalled here.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UninstallPlan {
    /// "trash" (moved to the Trash: `path`), "settings" (Windows: Settings → Apps), "android"
    /// (the system's uninstall prompt), or "none" (Pakyard doesn't know where it went).
    how: &'static str,
    path: Option<String>,
}

fn uninstall_plan(app: &store::TrackedApp) -> UninstallPlan {
    if cfg!(target_os = "android") {
        return match &app.options.android_package {
            Some(_) => UninstallPlan { how: "android", path: None },
            None => UninstallPlan { how: "none", path: None },
        };
    }
    if cfg!(windows) {
        return UninstallPlan { how: "settings", path: None };
    }
    // Only what Pakyard put there itself (an app bundle, an AppImage, a download): never a
    // file a package manager owns.
    // Where Pakyard installed it is known for sure. Otherwise, only an app it believes is
    // installed, and only one named exactly like it: a near name ("android" for Android
    // Studio) or the repository's name (often just "android" or "desktop") isn't enough to
    // move something to the Trash.
    let path = app.installed_path.clone().filter(|p| std::path::Path::new(p).exists());
    #[cfg(target_os = "macos")]
    let path = path.or_else(|| {
        app.installed_version.as_ref()?;
        launch::locate(&[app.name.as_str()])
            .filter(|p| p.extension().is_some_and(|x| x == "app") && launch::named_exactly(p, &[app.name.as_str()]))
            .map(|p| p.to_string_lossy().into_owned())
    });
    match path {
        Some(p) => UninstallPlan { how: "trash", path: Some(p) },
        None => UninstallPlan { how: "none", path: None },
    }
}

/// Uninstalls an app from releases: with `confirm` false it only says how it would; with
/// `confirm` true it does it, and stops tracking it unless Windows or Android still have to
/// finish (they ask the user themselves).
#[tauri::command]
async fn app_uninstall(handle: AppHandle, state: St<'_>, id: String, confirm: bool) -> Res<UninstallPlan> {
    let app = state.store.lock().await.data.apps.iter().find(|a| a.id == id).cloned().ok_or("That app is gone")?;
    let plan = uninstall_plan(&app);
    if !confirm {
        return Ok(plan);
    }
    match plan.how {
        "trash" => {
            #[cfg(desktop)]
            launch::trash(plan.path.as_deref().unwrap_or_default())?;
            history::record(vec![history::Entry {
                source: "app".into(),
                id: id.clone(),
                name: app.name.clone(),
                action: "uninstall".into(),
                from: app.installed_version.clone(),
                ok: true,
                by: "window".into(),
                ..Default::default()
            }]);
            state.store.lock().await.data.apps.retain(|a| a.id != id);
            state.save().await?;
        }
        "settings" => {
            use tauri_plugin_opener::OpenerExt;
            handle.opener().open_url("ms-settings:appsfeatures", None::<&str>).map_err(err)?;
        }
        "android" => {
            #[cfg(target_os = "android")]
            {
                use tauri_plugin_apk::ApkExt;
                handle.apk().uninstall(app.options.android_package.as_deref().unwrap_or_default()).map_err(err)?;
            }
        }
        _ => return Err(format!("Pakyard doesn't know where {} is installed: remove it the usual way, then Stop tracking", app.name)),
    }
    let _ = handle;
    Ok(plan)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppEdit {
    id: String,
    name: Option<String>,
    /// Some("") clears it.
    installed_version: Option<String>,
    options: Option<AppOptions>,
}

#[tauri::command]
async fn app_edit(handle: AppHandle, state: St<'_>, edit: AppEdit) -> Res<AppView> {
    let refetch;
    {
        let mut s = state.store.lock().await;
        let a = s.data.apps.iter_mut().find(|a| a.id == edit.id).ok_or("That app is gone")?;
        if let Some(n) = edit.name.filter(|n| !n.trim().is_empty()) {
            a.name = n;
        }
        if let Some(v) = edit.installed_version {
            a.installed_version = (!v.trim().is_empty()).then(|| v.trim().to_string());
        }
        refetch = edit.options.as_ref().is_some_and(|o| {
            // Each of these can change which release is offered.
            (o.prereleases, o.track_only, &o.asset_filter) != (a.options.prereleases, a.options.track_only, &a.options.asset_filter)
        });
        if let Some(o) = edit.options {
            a.options = o;
        }
    }
    if refetch {
        check_apps(&handle, &state, Some(vec![edit.id.clone()])).await.ok();
    }
    state.save().await?;
    let s = state.store.lock().await;
    s.data.apps.iter().find(|a| a.id == edit.id).map(view).ok_or_else(|| "That app is gone".into())
}

#[tauri::command]
async fn app_install(handle: AppHandle, state: St<'_>, id: String, asset: Option<String>, version: Option<String>) -> Res<AppView> {
    install_tracked(&handle, &state, &id, asset, version, "window").await
}

/// Downloads and installs a tracked app: its newest release, or the one asked for (`version`).
/// Everything it does, or fails to, goes in the history. `by` "auto" means nobody's watching:
/// anything that would open an installer is refused.
async fn install_tracked(handle: &AppHandle, state: &AppState, id: &str, asset: Option<String>, version: Option<String>, by: &str) -> Res<AppView> {
    let app = {
        let s = state.store.lock().await;
        s.data.apps.iter().find(|a| a.id == id).cloned().ok_or("That app is gone")?
    };
    if app.options.track_only {
        return Err(format!("{} is track only: use Mark as updated once you've installed it", app.name));
    }
    let newest = app.latest.clone();
    let release = match version.filter(|v| newest.as_ref().map(|n| &n.version) != Some(v)) {
        Some(v) => sources::releases(&state.http, &app.repo, &state.tokens().await)
            .await
            .map_err(err)?
            .into_iter()
            .find(|r| r.version == v)
            .ok_or_else(|| format!("{} {v} isn't among its releases any more", app.name))?,
        None => newest.clone().ok_or("No release to install yet: check for updates first")?,
    };
    let ranked = assets::rank(platform::current(), &release.assets, app.options.asset_filter.as_deref());
    let chosen = match &asset {
        Some(name) => release.assets.iter().find(|a| &a.name == name).cloned(),
        None => ranked.first().map(|(a, _)| a.clone()),
    }
    .ok_or_else(|| format!("{} {} has no download for this device", app.name, release.version))?;

    if cfg!(feature = "store") {
        // Store builds don't install other apps: the download opens in the browser.
        use tauri_plugin_opener::OpenerExt;
        handle.opener().open_url(chosen.url.clone(), None::<&str>).map_err(err)?;
        let s = state.store.lock().await;
        return s.data.apps.iter().find(|a| a.id == id).map(view).ok_or_else(|| "That app is gone".into());
    }
    let task = format!("app:{id}");
    let _ = handle.emit(
        "task",
        exec::TaskEvent { task: task.clone(), line: Some(format!("Downloading {}", chosen.name)), done: false, ok: true, warn: false },
    );
    let tokens = state.tokens().await;
    let token = tokens.for_repo(&app.repo).map(String::from);
    let older = app.installed_version.as_deref().is_some_and(|v| version::is_newer(v, &release.version));
    let opts = install::Options {
        keep: state.store.lock().await.data.settings.keep_previous,
        quiet: by == "auto",
        at: app.installed_path.clone().map(PathBuf::from),
        downgrade: older,
    };
    let out = exec::Out::Window(handle);
    let result = async {
        let file = install::download(out, &task, id, &state.http, &chosen, &release.assets, &app.repo, token.as_deref()).await?;
        install::install(out, &task, &file, &app.name, &opts).await
    }
    .await;
    let _ = handle.emit("progress", install::Progress { app: id.to_string(), stage: "done", received: 0, total: 0 });
    let entry = history::Entry {
        source: "app".into(),
        id: id.to_string(),
        name: app.name.clone(),
        action: if app.installed_version.is_none() { "install" } else if older { "back" } else { "update" }.into(),
        from: app.installed_version.clone(),
        to: Some(release.version.clone()),
        by: by.into(),
        ..Default::default()
    };
    let installed = match result {
        Ok(i) => i,
        Err(e) => {
            history::record(vec![history::Entry { note: Some(e.to_string()), ..entry }]);
            let _ = handle.emit(
                "task",
                exec::TaskEvent { task: task.clone(), line: Some(e.to_string()), done: true, ok: false, warn: false },
            );
            return Err(e.to_string());
        }
    };
    history::record(vec![history::Entry { ok: true, note: installed.handed_off.then(|| "Handed to the installer to finish".into()), ..entry }]);
    let _ = handle.emit(
        "task",
        exec::TaskEvent {
            task,
            line: Some(if installed.handed_off {
                "Handed to the installer: finish there.".into()
            } else {
                format!("Installed {} {}", app.name, release.version)
            }),
            done: true,
            ok: true,
            warn: false,
        },
    );
    let mut s = state.store.lock().await;
    let a = s.data.apps.iter_mut().find(|a| a.id == id).ok_or("That app is gone")?;
    // An older one was picked on purpose: don't offer the newest straight back.
    a.options.skip_version = newest.filter(|n| version::is_newer(&n.version, &release.version)).map(|n| n.version);
    if let (Some(path), Some(version)) = (installed.previous, a.installed_version.take()) {
        a.previous = Some(store::Previous { version, path });
    }
    a.installed_version = Some(release.version.clone());
    if installed.path.is_some() {
        a.installed_path = installed.path;
    }
    if installed.android_package.is_some() {
        a.options.android_package = installed.android_package;
    }
    let v = view(a);
    s.save().map_err(err)?;
    Ok(v)
}

/// A release that can be installed here, for choosing an older one.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VersionChoice {
    version: String,
    date: Option<String>,
    prerelease: bool,
    file: String,
}

/// The app's releases with something that installs on this device, newest first.
#[tauri::command]
async fn app_versions(state: St<'_>, id: String) -> Res<Vec<VersionChoice>> {
    let app = state.store.lock().await.data.apps.iter().find(|a| a.id == id).cloned().ok_or("That app is gone")?;
    let mut list = sources::releases(&state.http, &app.repo, &state.tokens().await).await.map_err(err)?;
    list.sort_by(|a, b| version::compare(&b.version, &a.version));
    Ok(list
        .into_iter()
        .filter_map(|r| {
            let (file, _) = assets::rank(platform::current(), &r.assets, app.options.asset_filter.as_deref()).into_iter().next()?;
            Some(VersionChoice { date: r.published_at.map(|d| d.chars().take(10).collect()), version: r.version, prerelease: r.prerelease, file: file.name })
        })
        .collect())
}

/// Puts back the copy the last update replaced, and stops offering the version it came from.
#[tauri::command]
async fn app_go_back(state: St<'_>, id: String) -> Res<AppView> {
    let mut s = state.store.lock().await;
    let a = s.data.apps.iter_mut().find(|a| a.id == id).ok_or("That app is gone")?;
    let prev = a.previous.clone().ok_or("There's no earlier copy of this one")?;
    let dest = a.installed_path.clone().ok_or("Pakyard doesn't know where this one went")?;
    let r = install::go_back(std::path::Path::new(&prev.path), std::path::Path::new(&dest));
    history::record(vec![history::Entry {
        source: "app".into(),
        id: id.clone(),
        name: a.name.clone(),
        action: "back".into(),
        from: a.installed_version.clone(),
        to: Some(prev.version.clone()),
        ok: r.is_ok(),
        note: r.as_ref().err().map(|e| e.to_string()),
        by: "window".into(),
        ..Default::default()
    }]);
    r.map_err(err)?;
    a.options.skip_version = a.latest.as_ref().map(|l| l.version.clone()).filter(|l| version::is_newer(l, &prev.version));
    a.installed_version = Some(prev.version);
    a.previous = None;
    let v = view(a);
    s.save().map_err(err)?;
    Ok(v)
}

#[tauri::command]
async fn history_get() -> Vec<history::Entry> {
    history::list()
}

#[tauri::command]
async fn history_clear() -> Res<()> {
    history::clear().map_err(err)
}

/// Updates that install themselves: apps set to, in the background, while they're closed.
/// Returns what was updated and what wasn't, for the notification. A version that failed isn't
/// tried again until Pakyard restarts.
async fn auto_update(handle: &AppHandle, state: &AppState, views: &[AppView], tried: &mut std::collections::HashSet<String>) -> (Vec<String>, Vec<String>) {
    let (mut done, mut failed) = (vec![], vec![]);
    for v in views.iter().filter(|v| v.update_available && v.app.options.auto_update && v.can_auto) {
        let ver = v.app.latest.as_ref().map(|l| l.version.clone()).unwrap_or_default();
        // Never under an open app: the next check gets it.
        if v.app.installed_path.as_deref().is_some_and(install::is_running) || !tried.insert(format!("{}@{ver}", v.app.id)) {
            continue;
        }
        match install_tracked(handle, state, &v.app.id, None, None, "auto").await {
            Ok(_) => done.push(format!("{} {ver}", v.app.name)),
            Err(_) => failed.push(v.app.name.clone()),
        }
    }
    (done, failed)
}

#[tauri::command]
async fn app_reveal(handle: AppHandle, state: St<'_>, id: String) -> Res<()> {
    let s = state.store.lock().await;
    let a = s.data.apps.iter().find(|a| a.id == id).ok_or("That app is gone")?;
    let path = a.installed_path.as_ref().ok_or("Pakyard doesn't know where this one went")?;
    install::reveal(exec::Out::Window(&handle), std::path::Path::new(path)).map_err(err)
}

// ── Package managers ────────────────────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManagerStatus {
    #[serde(flatten)]
    meta: managers::Meta,
    available: bool,
    version: Option<String>,
    /// The program Pakyard runs (the first on PATH).
    path: Option<String>,
    /// Other copies further along PATH, which Pakyard doesn't use.
    others: Vec<String>,
    /// `path` was picked in Settings rather than being the first on PATH.
    picked: bool,
    /// Has one command to update everything (pip doesn't: Pakyard queues each package).
    upgrade_all: bool,
    /// What it calls the places it gets packages from ("taps", "remotes"…), when Pakyard can
    /// change them.
    sources: Option<&'static str>,
    source_example: &'static str,
    /// Can install an exact version, so a package can go back to an earlier one.
    versions: bool,
}

#[tauri::command]
async fn managers_detect() -> Res<Vec<ManagerStatus>> {
    if cfg!(feature = "store") {
        // Sandboxed store builds can't run other programs.
        return Ok(vec![]);
    }
    let found = futures_util::future::join_all(managers::for_this_os().into_iter().map(|m| async move {
        let mut all = platform::find_all_programs(m.meta().program).into_iter().map(|p| p.to_string_lossy().into_owned());
        let path = all.next();
        let available = path.is_some();
        let version = if available { m.version().await } else { None };
        ManagerStatus {
            meta: m.meta().clone(),
            available,
            version,
            path,
            others: all.collect(),
            picked: platform::picked(m.meta().program).is_some(),
            upgrade_all: m.upgrade(&Scope::default(), None).is_ok() || m.upgrade(&Scope { dir: Some(PathBuf::from(".")) }, None).is_ok(),
            sources: managers::sources::word(m.meta().id),
            source_example: managers::sources::example(m.meta().id),
            versions: m.install_version(&Scope::default(), &Package::new("x", None), "1").is_ok(),
        }
    }))
    .await;
    Ok(found)
}

fn mgr(id: &str) -> Res<&'static dyn managers::Manager> {
    managers::get(id).ok_or_else(|| format!("Unknown package manager {id}"))
}

fn scope(dir: Option<String>) -> Scope {
    Scope { dir: dir.filter(|d| !d.is_empty()).map(PathBuf::from) }
}

#[tauri::command]
async fn pm_list(manager: String, dir: Option<String>) -> Res<Vec<Package>> {
    let mut v = mgr(&manager)?.list(&scope(dir)).await.map_err(err)?;
    v.sort_by_key(|p| p.name.to_lowercase());
    Ok(v)
}

#[tauri::command]
async fn pm_outdated(state: St<'_>, manager: String, dir: Option<String>) -> Res<Vec<Package>> {
    let s = scope(dir);
    let mut v = mgr(&manager)?.outdated(&s).await.map_err(err)?;
    let settings = state.store.lock().await.data.settings.clone();
    for p in &mut v {
        p.held = settings.is_held(&manager, s.dir.as_deref(), p);
    }
    if settings.security_check {
        security::annotate(&state.http, &manager, &mut v).await;
    }
    v.sort_by_key(|p| p.name.to_lowercase());
    Ok(v)
}

#[tauri::command]
async fn pm_search(manager: String, dir: Option<String>, query: String) -> Res<Vec<Package>> {
    if query.trim().len() < 2 {
        return Ok(vec![]);
    }
    mgr(&manager)?.search(&scope(dir), query.trim()).await.map_err(err)
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Install,
    Uninstall,
    Upgrade,
    UpgradeAll,
    /// Install the exact version in the package's `latest` (going back to it).
    InstallVersion,
    Refresh,
    AddSource,
    RemoveSource,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseNote {
    version: String,
    title: String,
    date: Option<String>,
    notes: String,
    url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PackageDetails {
    links: managers::details::Links,
    /// Releases newer than the installed version (or the latest few when it's current).
    releases: Vec<ReleaseNote>,
    /// The releases are newer than what's installed.
    newer: bool,
    error: Option<String>,
}

/// A package's details: links, and release notes from its repository when it has one.
#[tauri::command]
async fn pm_details(state: St<'_>, manager: String, package: Package) -> Res<PackageDetails> {
    let links = managers::details::links(&manager, &package).await;
    let mut out = PackageDetails { links, releases: vec![], newer: false, error: None };
    let Some(repo) = out.links.repository.as_deref().and_then(|r| sources::parse(r).ok()) else { return Ok(out) };
    let tokens = state.tokens().await;
    match sources::releases(&state.http, &repo, &tokens).await {
        Ok(list) => {
            let installed = package.version.as_deref().map(|v| v.split(',').next().unwrap_or(v).to_string());
            let pre_ok = installed.as_deref().is_some_and(|v| v.contains('-'));
            let list: Vec<_> = list.into_iter().filter(|r| pre_ok || !r.prerelease).collect();
            let newer: Vec<_> = match &installed {
                Some(v) => list.iter().filter(|r| version::is_newer(&r.version, v)).take(15).collect(),
                None => vec![],
            };
            out.newer = !newer.is_empty();
            let pick: Vec<_> = if newer.is_empty() { list.iter().take(5).collect() } else { newer };
            out.releases = pick
                .into_iter()
                .map(|r| ReleaseNote {
                    version: r.version.clone(),
                    title: r.title.clone(),
                    date: r.published_at.as_deref().map(|d| d.chars().take(10).collect()),
                    notes: r.notes.chars().take(20_000).collect(),
                    url: r.html_url.clone(),
                })
                .collect();
        }
        Err(e) => out.error = Some(e.to_string()),
    }
    Ok(out)
}

/// Where a manager's packages come from: its taps, repositories, remotes or registries.
#[tauri::command]
async fn pm_sources(manager: String, dir: Option<String>) -> Res<Vec<managers::sources::Source>> {
    managers::sources::list(&manager, &scope(dir)).await.map_err(err)
}

/// Run a change and stream its output as `task` events under `task`.
/// When a change failed because it can't write where the program keeps its packages (the
/// system's own Ruby or Python, a root-owned npm prefix), say so and what to do.
fn permission_hint(m: &dyn managers::Manager, lines: &[String]) -> Option<String> {
    if lines.iter().any(|l| l.contains("(-128)")) {
        return Some("→ The password prompt was cancelled, so nothing changed.".into());
    }
    if let Some(why) = lines.iter().find_map(|l| permissions::refused(l)) {
        return Some(format!("→ {why}"));
    }
    if m.meta().id == "mas" {
        let blocked = lines.iter().any(|l| l.contains("not permitted") || l.contains("permission"));
        return blocked.then(|| "→ macOS stopped Pakyard changing this app. Allow Pakyard in System Settings → Privacy & Security → App Management, then try again.".into());
    }
    let denied = lines.iter().any(|l| {
        let l = l.to_lowercase();
        l.contains("permission denied") || l.contains("filepermissionerror") || l.contains("eacces") || l.contains("write permissions")
    });
    if !denied {
        return None;
    }
    let all = platform::find_all_programs(m.meta().program);
    let using = all.first()?.display().to_string();
    Some(if all.len() > 1 {
        format!("→ {using} can't write where it keeps packages without admin rights. This manager's page lists the other copies on your PATH: pick one with \"Use this one\".")
    } else {
        format!("→ {using} can't write where it keeps packages without admin rights: it's probably the system's own copy. Installing your own (from Homebrew, for example) avoids this.")
    })
}

#[tauri::command]
async fn pm_run(
    handle: AppHandle,
    task: String,
    manager: String,
    dir: Option<String>,
    action: Action,
    package: Option<Package>,
    source: Option<managers::sources::Source>,
) -> Res<Option<String>> {
    let m = mgr(&manager)?;
    let s = scope(dir);
    let need = || package.as_ref().ok_or_else(|| "Pick a package".to_string());
    let cmd = match action {
        Action::Install => m.install(&s, need()?),
        Action::Uninstall => m.uninstall(&s, need()?),
        Action::Upgrade => m.upgrade(&s, Some(need()?)),
        Action::UpgradeAll => m.upgrade(&s, None),
        Action::InstallVersion => {
            let p = need()?;
            m.install_version(&s, p, p.latest.as_deref().ok_or("Say which version")?)
        }
        Action::Refresh => m.refresh().ok_or_else(|| anyhow::anyhow!("{} has nothing to refresh", m.meta().name)),
        Action::AddSource | Action::RemoveSource => {
            let src = source.as_ref().ok_or_else(|| "Say which source".to_string())?;
            if matches!(action, Action::AddSource) {
                managers::sources::add(&manager, &s, &src.name, src.url.as_deref()).await
            } else {
                managers::sources::remove(&manager, &s, &src.name).await
            }
        }
    };
    let busy = |e: String| {
        let _ = handle.emit("task", exec::TaskEvent { task: task.clone(), line: Some(e.clone()), done: true, ok: false, warn: false });
        e
    };
    let cmd = cmd.map_err(|e| busy(e.to_string()))?;
    let target = match action {
        Action::UpgradeAll | Action::Refresh => None,
        Action::AddSource | Action::RemoveSource => source.as_ref().map(|x| format!("source:{}", x.name)),
        _ => package.as_ref().map(|p| p.id.clone()),
    };
    let _lock = Running::claim(&manager, s.dir.as_deref(), target).map_err(busy)?;
    let out = exec::Out::Window(&handle);
    let before = managers::verify::before(m, &s, matches!(action, Action::UpgradeAll)).await;
    // stream_lines reports its own spawn errors to the window.
    let mut ran = exec::stream_lines(out, &task, &cmd, false).await.map_err(err)?;
    let installs = matches!(action, Action::Install | Action::Upgrade);
    if installs {
        if let Some((again, why)) = m.retry(&cmd, &ran.lines) {
            let _ = handle.emit("task", exec::TaskEvent { task: task.clone(), line: Some(why), ..Default::default() });
            ran = exec::stream_lines(out, &task, &again, false).await.map_err(err)?;
        }
    }
    let log = |ok: bool, note: Option<String>| {
        let verb = match action {
            Action::Install => "install",
            Action::Upgrade => "update",
            Action::Uninstall => "uninstall",
            Action::InstallVersion => "back",
            _ => return,
        };
        history::record(history::packages(&manager, s.dir.as_deref(), verb, "window", package.as_slice(), ok, note));
    };
    if !ran.ok {
        let why = ran.lines.iter().rev().find(|l| l.to_lowercase().contains("error")).or(ran.lines.last()).map(|l| exec::strip_ansi(l));
        log(false, why.clone());
        if let (Action::UpgradeAll, Some(b)) = (&action, &before) {
            // Some may have got through before it stopped.
            record_all(m, &s, b, "window", why).await;
        }
        if let Some(hint) = permission_hint(m, &ran.lines) {
            let _ = handle.emit("task", exec::TaskEvent { task: task.clone(), line: Some(hint), ..Default::default() });
        }
        exec::finish(out, &task, format!("Exited with code {}", ran.code.unwrap_or(-1)), false, false);
        return Err(format!("{} failed", cmd.display()));
    }
    let change = match (&action, &package) {
        (Action::Install, Some(p)) => Some(managers::verify::Change::Install(p)),
        (Action::Upgrade | Action::InstallVersion, Some(p)) => Some(managers::verify::Change::Upgrade(p)),
        (Action::Uninstall, Some(p)) => Some(managers::verify::Change::Uninstall(p)),
        (Action::UpgradeAll, _) => Some(managers::verify::Change::UpgradeAll(before.clone())),
        _ => None,
    };
    if let (Action::UpgradeAll, Some(b)) = (&action, &before) {
        record_all(m, &s, b, "window", None).await;
    }
    let warning = match change {
        Some(c) => managers::verify::check(m, &s, c).await,
        None => None,
    };
    log(warning.is_none(), warning.clone());
    match &warning {
        Some(w) => exec::finish(out, &task, format!("⚠ {w}"), true, true),
        None => exec::finish(out, &task, "Done.".into(), true, false),
    }
    Ok(warning)
}

/// Puts an "update everything" in the history, package by package.
pub(crate) async fn record_all(m: &dyn managers::Manager, s: &Scope, before: &[Package], by: &str, note: Option<String>) {
    let Some((done, stuck)) = managers::verify::after_all(m, s, before).await else { return };
    let mut list = history::packages(m.meta().id, s.dir.as_deref(), "update", by, &done, true, None);
    list.extend(history::packages(m.meta().id, s.dir.as_deref(), "update", by, &stuck, false, note.or_else(|| Some("Still on the same version afterwards".into()))));
    history::record(list);
}

/// Changes in flight, as (manager, project folder, package; None for everything). A second
/// click while a package is still updating (a cargo build can take minutes) is turned away
/// instead of starting another process on the same thing.
static RUNNING: std::sync::Mutex<Vec<(String, Option<PathBuf>, Option<String>)>> = std::sync::Mutex::new(Vec::new());

struct Running((String, Option<PathBuf>, Option<String>));

impl Running {
    fn claim(manager: &str, dir: Option<&std::path::Path>, pkg: Option<String>) -> Result<Running, String> {
        let mut all = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        let dir = dir.map(PathBuf::from);
        let clash = all.iter().find(|(m, d, p)| m == manager && *d == dir && (p.is_none() || pkg.is_none() || *p == pkg));
        if let Some((_, _, p)) = clash {
            return Err(match p {
                Some(p) => format!("{p} is already being changed. Wait for that to finish."),
                None => "An update of everything here is already running. Wait for it to finish.".into(),
            });
        }
        let key = (manager.to_string(), dir, pkg);
        all.push(key.clone());
        Ok(Running(key))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut all = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = all.iter().position(|k| *k == self.0) {
            all.remove(i);
        }
    }
}

// ── Projects ────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn workspace_add(state: St<'_>, dir: String, managers: Option<Vec<String>>) -> Res<Workspace> {
    let path = PathBuf::from(&dir);
    if !path.is_dir() {
        return Err(format!("{dir} isn't a folder"));
    }
    let found: Vec<String> = match managers {
        Some(m) if !m.is_empty() => m,
        _ => managers::detect_project(&path).into_iter().map(String::from).collect(),
    };
    if found.is_empty() {
        return Err("No package.json, pyproject.toml, requirements.txt or virtualenv in that folder".into());
    }
    let ws = Workspace {
        id: store::new_id(),
        name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(dir.clone()),
        dir,
        managers: found,
    };
    let mut s = state.store.lock().await;
    if let Some(existing) = s.data.workspaces.iter().find(|w| w.dir == ws.dir) {
        return Ok(existing.clone());
    }
    s.data.workspaces.push(ws.clone());
    s.save().map_err(err)?;
    Ok(ws)
}

#[tauri::command]
async fn workspace_remove(state: St<'_>, id: String) -> Res<()> {
    state.store.lock().await.data.workspaces.retain(|w| w.id != id);
    state.save().await
}

#[tauri::command]
async fn project_check(manager: String, dir: String) -> Res<()> {
    mgr(&manager)?.check_project(&PathBuf::from(dir)).map_err(err)
}

// ── Settings, import and export ─────────────────────────────────────────────────────

#[tauri::command]
async fn settings_save(app: AppHandle, state: St<'_>, mut settings: Settings) -> Res<Settings> {
    {
        let mut s = state.store.lock().await;
        // The window's copy may be older than the last update check: keep what that found.
        let old = &s.data.settings;
        settings.update_last_check = old.update_last_check;
        settings.update_latest = old.update_latest.clone();
        settings.update_url = old.update_url.clone();
        settings.update_ahead = old.update_ahead.clone();
        s.data.settings = settings.clone();
        s.save().map_err(err)?;
    }
    #[cfg(desktop)]
    {
        desktop::set_autostart(&app, settings.launch_at_login);
        desktop::refresh_tray(&app, &settings);
    }
    android_schedule(&app, &state).await;
    let _ = &app;
    Ok(settings)
}

/// Android: (re)schedule the background check with the current interval and switch.
async fn android_schedule(app: &AppHandle, state: &AppState) {
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        let s = state.store.lock().await;
        let _ = s.save();
        let set = &s.data.settings;
        let _ = app.apk().schedule_checks(
            &s.watch_file().to_string_lossy(),
            set.check_every_hours,
            set.background_android,
            set.notify,
        );
    }
    let _ = (app, state);
}

/// Dual-screen devices: show the window's update list on the other display. Resolves
/// whether there was one.
#[tauri::command]
async fn second_screen(app: AppHandle, json: Option<String>) -> Res<bool> {
    use tauri_plugin_apk::ApkExt;
    match json {
        Some(j) => app.apk().show_secondary(&j).map_err(err),
        None => app.apk().hide_secondary().map(|_| false).map_err(err),
    }
}

// ── Helpers shared with updates.rs ──────────────────────────────────────────────────

pub(crate) async fn with_settings(app: &AppHandle, f: impl FnOnce(&mut Settings)) {
    let state = app.state::<Arc<AppState>>();
    let mut s = state.store.lock().await;
    f(&mut s.data.settings);
    let _ = s.save();
}

pub(crate) async fn read_settings<T>(app: &AppHandle, f: impl FnOnce(&Settings) -> T) -> T {
    let state = app.state::<Arc<AppState>>();
    let s = state.store.lock().await;
    f(&s.data.settings)
}

pub(crate) async fn refresh_tray(app: &AppHandle) {
    #[cfg(desktop)]
    {
        let s = read_settings(app, |s| s.clone()).await;
        desktop::refresh_tray(app, &s);
    }
    let _ = app;
}

/// The window's count of everything waiting (apps and every package manager), for the tray.
#[tauri::command]
async fn set_update_count(app: AppHandle, count: usize, parts: Option<Vec<(String, usize)>>) {
    #[cfg(desktop)]
    {
        desktop::UPDATE_COUNT.store(count, std::sync::atomic::Ordering::Relaxed);
        *popover::PARTS.lock().unwrap_or_else(|e| e.into_inner()) = parts.clone().unwrap_or_default();
        let _ = app.emit_to("popover", "popover-show", ());
    }
    {
        let state = app.state::<Arc<AppState>>();
        let s = state.store.lock().await;
        push_widget(&app, &s.data.apps);
    }
    let _ = (count, parts);
    refresh_tray(&app).await;
}

/// Everything the popover shows.
#[tauri::command]
async fn popover_state(state: St<'_>) -> Res<serde_json::Value> {
    #[cfg(desktop)]
    {
        let s = state.store.lock().await.data.settings.clone();
        let apps: Vec<_> = if s.tray_apps {
            s.launcher.iter().enumerate().filter(|(_, it)| it.menu).map(|(i, it)| serde_json::json!({ "index": i, "key": it.key, "name": it.name, "path": it.path, "names": it.names, "command": it.command.is_some() })).collect()
        } else {
            vec![]
        };
        let newer = updates::is_newer(&s.update_latest, updates::CURRENT);
        return Ok(serde_json::json!({
            "count": desktop::UPDATE_COUNT.load(std::sync::atomic::Ordering::Relaxed),
            "parts": *popover::PARTS.lock().unwrap_or_else(|e| e.into_inner()),
            "apps": apps,
            "trayApps": s.tray_apps,
            "layout": if s.tray_layout == "list" { "list" } else { "grid" },
            "launcher": s.launcher.len(),
            "theme": s.theme,
            "version": updates::CURRENT,
            "newer": newer.then_some(s.update_latest.clone()),
        }));
    }
    #[allow(unreachable_code)]
    {
        let _ = state;
        Err("No popover here".into())
    }
}

/// A popover button: "updates", "open", "discover", "launcher", "settings" or "check".
#[tauri::command]
async fn popover_do(app: AppHandle, action: String) {
    #[cfg(desktop)]
    {
        popover::hide(&app);
        desktop::show_main(&app);
        if action != "open" {
            let _ = app.emit_to("main", "navigate", action.clone());
        }
    }
    let _ = (app, action);
}

/// An installed app's icon, as a data URL (macOS and Linux).
#[tauri::command]
async fn app_icon(path: String) -> Option<String> {
    #[cfg(desktop)]
    return tokio::task::spawn_blocking(move || popover::icon(&path)).await.ok().flatten();
    #[allow(unreachable_code)]
    {
        let _ = path;
        None
    }
}

/// The popover's Grid / List switch.
#[tauri::command]
async fn popover_layout(app: AppHandle, layout: String) {
    let l = if layout == "list" { "list" } else { "grid" };
    with_settings(&app, |s| s.tray_layout = l.into()).await;
    let _ = app.emit_to("main", "apps-changed", ());
}

#[tauri::command]
async fn popover_fit(app: AppHandle, height: f64) {
    #[cfg(desktop)]
    popover::fit(&app, height);
    let _ = (app, height);
}

#[tauri::command]
async fn popover_hide(app: AppHandle) {
    #[cfg(desktop)]
    popover::hide(&app);
    let _ = app;
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SelfInfo {
    current: &'static str,
    latest: String,
    newer: bool,
    /// A newer version that has no build for this system.
    ahead: Option<String>,
    /// A newer version already installed over this one, waiting for a restart.
    waiting: Option<String>,
    how: &'static str,
    kofi: &'static str,
}

#[tauri::command]
async fn self_info(app: AppHandle) -> SelfInfo {
    let (latest, ahead) = read_settings(&app, |s| (s.update_latest.clone(), s.update_ahead.clone())).await;
    SelfInfo {
        current: updates::CURRENT,
        newer: updates::is_newer(&latest, updates::CURRENT),
        ahead: Some(ahead).filter(|a| updates::is_newer(a, updates::CURRENT)),
        latest,
        waiting: updates::waiting(),
        how: updates::how(),
        kofi: "https://ko-fi.com/slastrina",
    }
}

#[tauri::command]
async fn export_data(state: St<'_>) -> Res<String> {
    let s = state.store.lock().await;
    serde_json::to_string_pretty(&setup::export(&s.data)).map_err(err)
}

/// Saves this computer's whole setup to a file: apps, packages, sources, shortcuts, settings.
#[tauri::command]
async fn setup_save(state: St<'_>, path: String) -> Res<()> {
    let data = state.store.lock().await.data.clone();
    let text = serde_json::to_string_pretty(&setup::capture(&data).await).map_err(err)?;
    tokio::fs::write(path, text).await.map_err(err)
}

/// Reads a setup file and says what's missing here. The text comes back for `setup_apply`.
#[tauri::command]
async fn setup_open(state: St<'_>, path: String) -> Res<(setup::Plan, String)> {
    let text = tokio::fs::read_to_string(path).await.map_err(err)?;
    let data = state.store.lock().await.data.clone();
    Ok((setup::plan(&text, &data).await.map_err(err)?, text))
}

/// Takes over the chosen parts of a setup file that aren't packages (the window queues
/// those). Returns the ids of apps that are tracked now but not installed.
#[tauri::command]
async fn setup_apply(handle: AppHandle, state: St<'_>, text: String, apps: bool, settings: bool, shortcuts: bool) -> Res<Vec<String>> {
    let v: serde_json::Value = serde_json::from_str(&text).map_err(err)?;
    if settings {
        let mut s = state.store.lock().await;
        s.data.settings = setup::merge_settings(&s.data.settings, &v["settings"]);
        s.save().map_err(err)?;
    }
    #[cfg(desktop)]
    if shortcuts {
        let home = PathBuf::from(platform::home_dir().unwrap_or_default());
        let have = crate::shortcuts::load();
        for sc in setup::shortcuts_in(&v).into_iter().filter(|s| !have.iter().any(|h| h.name == s.name)) {
            let _ = crate::shortcuts::bind(&sc.name, &sc.target, sc.dir, &home);
        }
    }
    let _ = shortcuts;
    if !apps {
        return Ok(vec![]);
    }
    let before: Vec<String> = state.store.lock().await.data.apps.iter().map(|a| a.id.clone()).collect();
    import_text(&handle, &state, setup::apps_only(&text)).await?;
    let s = state.store.lock().await;
    Ok(s.data.apps.iter().filter(|a| !before.contains(&a.id) && a.installed_version.is_none() && !a.options.track_only && !view(a).candidates.is_empty()).map(|a| a.id.clone()).collect())
}

// ── Clean up ────────────────────────────────────────────────────────────────────────

#[cfg(desktop)]
#[tauri::command]
async fn cleanup_scan(handle: AppHandle) -> Res<Vec<cleanup::Item>> {
    let downloads = install::downloads_dir(exec::Out::Window(&handle)).map_err(err)?;
    Ok(cleanup::scan(&downloads).await)
}

#[cfg(desktop)]
#[tauri::command]
async fn cleanup_run(handle: AppHandle, state: St<'_>, task: String, id: String) -> Res<()> {
    let out = exec::Out::Window(&handle);
    let downloads = install::downloads_dir(out).map_err(err)?;
    let mut ran = false;
    let r = cleanup::clean(&id, &downloads, |c| {
        ran = true;
        let (handle, task) = (handle.clone(), task.clone());
        async move { exec::stream(exec::Out::Window(&handle), &task, &c).await }
    })
    .await;
    if !ran {
        exec::finish(out, &task, r.as_ref().map_or_else(|e| e.to_string(), |_| "Done.".into()), r.is_ok(), false);
    }
    if id == "previous" && r.is_ok() {
        let mut s = state.store.lock().await;
        for a in &mut s.data.apps {
            a.previous = None;
        }
        s.save().map_err(err)?;
    }
    r.map_err(err)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportResult {
    /// New apps tracked.
    added: usize,
    /// Apps already tracked that the file filled in (an installed version, settings).
    merged: usize,
    /// Apps already tracked, with nothing new in the file.
    unchanged: usize,
    /// Entries whose link isn't a source Pakyard reads (a store page, say), by name.
    unsupported: Vec<String>,
    /// Projects added or extended.
    workspaces: usize,
}

/// Accepts a Pakyard export, another Android updater's export, any JSON list of apps with a
/// `url`, or plain text with one repository link per line. Merges over what's tracked: new
/// apps are added, known ones are filled in, nothing is removed or overwritten.
#[tauri::command]
async fn import_data(handle: AppHandle, state: St<'_>, text: String) -> Res<ImportResult> {
    import_text(&handle, &state, text).await
}

async fn import_text(handle: &AppHandle, state: &AppState, text: String) -> Res<ImportResult> {
    let parsed = import::parse(&text);
    let mut r = ImportResult { added: 0, merged: 0, unchanged: 0, unsupported: vec![], workspaces: 0 };
    let mut new_ids = vec![];
    let mut touched = std::collections::HashMap::<String, bool>::new();
    {
        let mut s = state.store.lock().await;
        for inc in parsed.apps {
            let repo = if inc.not_repo { Err(anyhow::anyhow!("not a repository")) } else { sources::parse(&inc.url) };
            let Ok(repo) = repo else {
                r.unsupported.push(inc.name.clone().unwrap_or(inc.url.clone()));
                continue;
            };
            if let Some(app) = s.data.apps.iter_mut().find(|a| a.repo == repo) {
                // The same repository twice in one file is two variants of an app (a
                // nightly and a stable, with their own filters): the first one stands, as
                // Pakyard tracks one app per repository. Otherwise it's already tracked:
                // fold the file's details in.
                if new_ids.contains(&app.id) {
                    continue;
                }
                let changed = import::merge_into(app, inc);
                *touched.entry(app.id.clone()).or_insert(false) |= changed;
                continue;
            }
            let id = store::new_id();
            new_ids.push(id.clone());
            let mut options = inc.options;
            package_of(&repo, &mut options);
            s.data.apps.push(TrackedApp {
                id,
                name: inc.name.unwrap_or_else(|| repo.name().to_string()),
                repo,
                installed_version: inc.installed,
                latest: None,
                ahead: None,
                options,
                last_checked: None,
                last_error: None,
                installed_path: None,
                added_at: store::now(),
                previous: None,
            });
            r.added += 1;
        }
        for w in parsed.workspaces {
            if import::merge_workspace(&mut s.data.workspaces, w) {
                r.workspaces += 1;
            }
        }
        s.save().map_err(err)?;
    }
    r.merged = touched.values().filter(|c| **c).count();
    r.unchanged = touched.len() - r.merged;
    if !new_ids.is_empty() {
        let _ = check_apps(handle, state, Some(new_ids)).await;
    }
    Ok(r)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GithubStatus {
    /// "token" (one pasted in Settings), "gh" (the GitHub CLI's login), or "none".
    using: &'static str,
    /// The account the token belongs to, when GitHub says.
    login: Option<String>,
    remaining: Option<u64>,
    limit: Option<u64>,
    /// Minutes until the hourly allowance resets.
    resets_in: Option<u64>,
}

/// Settings → Access tokens: what Pakyard is using to talk to GitHub, and how much of the
/// hour's allowance is left. Asking costs nothing against the limit.
#[tauri::command]
async fn github_status(state: St<'_>) -> Res<GithubStatus> {
    let own = state.store.lock().await.data.settings.github_token.clone().filter(|t| !t.trim().is_empty());
    let (using, token) = match own {
        Some(t) => ("token", Some(t)),
        None => match gh_cli_token() {
            Some(t) => ("gh", Some(t)),
            None => ("none", None),
        },
    };
    let ask = |url: &str| {
        let r = state.http.get(url).header("Accept", "application/vnd.github+json");
        match &token {
            Some(t) => r.bearer_auth(t),
            None => r,
        }
    };
    let mut out = GithubStatus { using, login: None, remaining: None, limit: None, resets_in: None };
    if let Ok(r) = ask("https://api.github.com/rate_limit").send().await {
        if let Ok(v) = r.json::<serde_json::Value>().await {
            let core = &v["resources"]["core"];
            out.remaining = core["remaining"].as_u64();
            out.limit = core["limit"].as_u64();
            out.resets_in = core["reset"].as_u64().map(|r| r.saturating_sub(store::now()).div_ceil(60));
        }
    }
    if token.is_some() {
        if let Ok(r) = ask("https://api.github.com/user").send().await {
            if r.status().is_success() {
                if let Ok(v) = r.json::<serde_json::Value>().await {
                    out.login = v["login"].as_str().map(String::from);
                }
            }
        }
    }
    Ok(out)
}

/// Settings → Test: does this token work, and how much rate limit is left?
#[tauri::command]
async fn token_test(state: St<'_>, kind: sources::SourceKind, host: String, token: Option<String>) -> Res<String> {
    let token = match token.filter(|t| !t.trim().is_empty()) {
        Some(t) => t.trim().to_string(),
        None if kind == sources::SourceKind::Github => gh_cli_token().ok_or("No token here, and no GitHub CLI login to borrow")?,
        None => return Err("Paste a token first".into()),
    };
    sources::test_token(&state.http, kind, host.trim(), &token).await.map_err(err)
}

#[tauri::command]
async fn import_path(handle: AppHandle, state: St<'_>, path: String) -> Res<ImportResult> {
    // Android's file picker hands over a content:// link, not a path.
    let text = if path.starts_with("content://") {
        use tauri_plugin_apk::ApkExt;
        handle.apk().read_uri(&path).map_err(|e| format!("Couldn't read that file: {e}"))?
    } else {
        tokio::fs::read_to_string(&path).await.map_err(|e| format!("Couldn't read {path}: {e}"))?
    };
    import_data(handle, state, text).await
}

/// Android: what Pakyard was opened for, handed over once: a file opened with it ("Open
/// with") or shared to it, or the page the widget or a notification leads to.
#[tauri::command]
async fn shared_take(handle: AppHandle) -> Option<tauri_plugin_apk::Shared> {
    use tauri_plugin_apk::ApkExt;
    handle.apk().take_shared().ok()
}

/// An app list shared as a link: a Pakyard export, another updater's export, or links.
#[tauri::command]
async fn import_url(handle: AppHandle, state: St<'_>, url: String) -> Res<ImportResult> {
    let url = url.trim().to_string();
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Paste a link that starts with https://".into());
    }
    let r = state.http.get(&url).send().await.map_err(|e| format!("Couldn't reach {url}: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("{url} answered {}", r.status()));
    }
    let text = r.text().await.map_err(err)?;
    if text.trim_start().starts_with('<') {
        return Err("That link is a web page, not a list: link to the file itself (on GitHub, its Raw link)".into());
    }
    import_data(handle, state, text).await
}

#[tauri::command]
async fn export_to(state: St<'_>, path: String) -> Res<()> {
    let text = export_data(state).await?;
    tokio::fs::write(&path, text).await.map_err(|e| format!("Couldn't write {path}: {e}"))
}

/// The OS's own update screen: System Settings → Software Update, Windows Update, or
/// Android's system update page.
#[tauri::command]
async fn open_system_updates(handle: AppHandle) -> Res<()> {
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        return handle.apk().open_system_updates().map_err(err);
    }
    #[cfg(not(target_os = "android"))]
    {
        use tauri_plugin_opener::OpenerExt;
        let url = match platform::current().os {
            platform::Os::Macos => "x-apple.systempreferences:com.apple.Software-Update-Settings.extension",
            platform::Os::Windows => "ms-settings:windowsupdate",
            _ => return Err("Use your distribution's software updater for anything Pakyard doesn't list".into()),
        };
        handle.opener().open_url(url, None::<&str>).map_err(err)
    }
}

#[tauri::command]
async fn open_url(handle: AppHandle, url: String) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only web links open from here".into());
    }
    handle.opener().open_url(url, None::<&str>).map_err(err)
}

// ── Background checks ───────────────────────────────────────────────────────────────

/// What one background pass found for one package manager, sent to the window so its counts
/// fill in without asking every manager again.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BackgroundOutdated {
    manager: String,
    packages: Vec<Package>,
}

/// `open` is where a click goes: a page of Pakyard's ("updates", "settings") or a link.
fn notify_desktop(handle: &AppHandle, title: &str, body: &str, open: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = handle.notification().builder().title(title).body(body).extra("open", open).show();
}

/// Clicking a notification goes where it was about.
#[cfg(desktop)]
fn follow_notification_clicks(app: &AppHandle) {
    use tauri_plugin_notification::NotificationExt;
    let handle = app.clone();
    let _ = app.notification().on_action(move |a| {
        let Some(open) = a.notification().and_then(|n| n.extra().get("open")).and_then(|v| v.as_str()).map(String::from) else { return };
        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            desktop::show_main(&h);
            if open.starts_with("https://") {
                // The token gets pasted in Settings, so have that ready behind the browser.
                use tauri_plugin_opener::OpenerExt;
                let _ = h.emit("navigate", "tokens");
                let _ = h.opener().open_url(open, None::<&str>);
            } else {
                let _ = h.emit("navigate", open);
            }
        });
    });
}

/// A scheduled check was cut short by a host's request limit: say so (the caller keeps it to
/// once a day for each host), with a click leading to how to fix it.
async fn notify_limited(handle: &AppHandle, state: &AppState, host: &str, count: usize) {
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        let _ = handle.apk().notify_limited(host, count, state.tokens().await.has(host));
    }
    #[cfg(desktop)]
    {
        let who = match host {
            "github.com" => "GitHub",
            "gitlab.com" => "GitLab",
            "codeberg.org" => "Codeberg",
            h => h,
        };
        let apps = if count == 1 { "1 app wasn't checked".to_string() } else { format!("{count} apps weren't checked") };
        let (body, open) = match token_help(state, host).await {
            Some(link) => (format!("{apps}. A free access token fixes this: click to see how to make one."), link),
            None if state.tokens().await.has(host) => (format!("{apps}. The limit resets by itself, and Pakyard tries again at the next check."), "tokens"),
            None => (format!("{apps}. An access token in Settings raises the limit."), "tokens"),
        };
        notify_desktop(handle, &format!("{who} is limiting update checks"), &body, open);
    }
    let _ = (handle, state, host, count);
}

/// A notification, wherever Settings sends them: the desktop, a Rattleboard, or both (and the
/// desktop whenever the board can't be reached).
async fn notify(handle: &AppHandle, title: &str, items: String) {
    let (to, board) = read_settings(handle, |s| (s.notify_to.clone(), s.rattleboard.clone())).await;
    let body = format!("{title}: {items}");
    rattleboard::deliver(&to, &board, title, &items, || notify_desktop(handle, "Pakyard", &body, "updates")).await;
    let _ = handle.emit("rattleboard-status", ());
}

// ── Rattleboard ─────────────────────────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RbDetect {
    /// The Rattleboard app is on this computer.
    installed: bool,
    /// And running, with its API server answering.
    running: bool,
}

#[tauri::command]
async fn rattleboard_detect() -> RbDetect {
    #[cfg(desktop)]
    {
        let installed = rattleboard::find_binary().is_some();
        let running = rattleboard::running(&rattleboard::local_url()).await;
        return RbDetect { installed: installed || running, running };
    }
    #[allow(unreachable_code)]
    RbDetect { installed: false, running: false }
}

/// Connects a board: "local" (this computer's Rattleboard; a pair link is optional) or
/// "network" (a pair link, or an address and key). Checks it answers before saving.
#[tauri::command]
async fn rattleboard_connect(app: AppHandle, mode: String, link: Option<String>, url: Option<String>, key: Option<String>) -> Res<rattleboard::Board> {
    let nonempty = |s: Option<String>| s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    let pair = nonempty(link).map(|l| rattleboard::parse_pair(&l)).transpose()?;
    let key = pair.as_ref().map(|p| p.1.clone()).or(nonempty(key));
    let board = match mode.as_str() {
        "local" => {
            let base = rattleboard::local_url();
            let name = match &key {
                Some(k) => rattleboard::probe(&base, k).await?,
                None => {
                    #[cfg(desktop)]
                    if rattleboard::find_binary().is_none() && !rattleboard::running(&base).await {
                        return Err("Rattleboard isn't installed on this computer. Get it from iokig.com/rattleboard.".into());
                    }
                    "This computer".into()
                }
            };
            rattleboard::Board { mode, url: base, name, key }
        }
        "network" => {
            let base = match &pair {
                Some(p) => p.0.clone(),
                None => rattleboard::normalize_url(&url.unwrap_or_default())?,
            };
            let k = key.ok_or("Paste the board's pair link, or its key")?;
            let name = rattleboard::probe(&base, &k).await?;
            rattleboard::Board { mode, url: base, name, key: Some(k) }
        }
        other => return Err(format!("Unknown mode {other}")),
    };
    with_settings(&app, |s| {
        s.rattleboard = board.clone();
        if s.notify_to == "desktop" {
            s.notify_to = "both".into();
        }
    })
    .await;
    Ok(board)
}

#[tauri::command]
async fn rattleboard_test(app: AppHandle) -> Res<()> {
    let b = read_settings(&app, |s| s.rattleboard.clone()).await;
    rattleboard::test(&b).await
}

#[tauri::command]
async fn rattleboard_disconnect(app: AppHandle) -> Res<()> {
    with_settings(&app, |s| {
        s.rattleboard = Default::default();
        s.notify_to = "desktop".into();
    })
    .await;
    Ok(())
}

/// The last thing sent (or not), for Settings: { at, text }.
#[tauri::command]
fn rattleboard_status() -> Option<serde_json::Value> {
    rattleboard::status().map(|(at, text)| serde_json::json!({ "at": at, "text": text }))
}

/// Opened again this soon after a check, Pakyard doesn't check again.
const OPEN_CHECK_GAP: u64 = 15 * 60;

/// Is a background check due? `hours` is the schedule (0 for never); `opened` is whether
/// Pakyard has just been opened, with checking on open turned on.
fn check_due(now: u64, last: u64, hours: u32, opened: bool) -> bool {
    let since = now.saturating_sub(last);
    (hours > 0 && since >= hours as u64 * 3600) || (opened && since >= OPEN_CHECK_GAP)
}

/// When Pakyard opens (if turned on) and every `check_every_hours`: tracked apps, and (on desktop, when turned on) every package
/// manager and system updater. Anything new since the last notification gets one
/// notification. The loop wakes every few minutes, so a changed interval applies quickly.
fn started_hidden() -> bool {
    #[cfg(desktop)]
    return desktop::started_hidden();
    #[allow(unreachable_code)]
    false
}

fn spawn_background_checks(handle: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        let mut announced: std::collections::HashSet<String> = Default::default();
        let mut tried: std::collections::HashSet<String> = Default::default();
        let mut limited_said: std::collections::HashMap<String, u64> = Default::default();
        // Starting with a window counts as opening it; starting at login in the tray doesn't.
        let mut opened = !started_hidden();
        loop {
            merge_inbox(&handle, &state).await;
            let (hours, on_open, last_run, notify_on, managers_on, hidden) = {
                let st = state.store.lock().await;
                let s = &st.data.settings;
                (s.check_every_hours, s.check_on_open, st.data.last_check, s.notify, s.check_managers, s.hidden_managers.iter().chain(&s.unchecked_managers).cloned().collect::<Vec<_>>())
            };
            if check_due(store::now(), last_run, hours, opened && on_open) {
                {
                    let mut s = state.store.lock().await;
                    s.data.last_check = store::now();
                    let _ = s.save();
                }
                let mut fresh: Vec<String> = vec![];
                let mut limited = Default::default();
                if let Ok((views, l)) = check_apps_limited(&handle, &state, None).await {
                    limited = l;
                    let _ = handle.emit("apps-changed", ());
                    let (done, failed) = auto_update(&handle, &state, &views, &mut tried).await;
                    if !done.is_empty() || !failed.is_empty() {
                        let _ = handle.emit("apps-changed", ());
                    }
                    if notify_on && !done.is_empty() {
                        notify(&handle, "Updated", done.join(", ")).await;
                    }
                    if notify_on && !failed.is_empty() {
                        notify(&handle, "Didn't update by itself", format!("{}. Update history says why", failed.join(", "))).await;
                    }
                    // What just updated itself isn't waiting any more.
                    let auto: Vec<String> = { state.store.lock().await.data.apps.iter().map(view).filter(|v| !v.update_available).map(|v| v.app.id).collect() };
                    for v in views.iter().filter(|v| v.update_available && !auto.contains(&v.app.id) && !failed.contains(&v.app.name)) {
                        let ver = v.app.latest.as_ref().map(|l| l.version.as_str()).unwrap_or("");
                        if announced.insert(format!("app:{}@{ver}", v.app.id)) {
                            fresh.push(format!("{} {ver}", v.app.name));
                        }
                    }
                }
                if managers_on && cfg!(desktop) {
                    for m in managers::for_this_os() {
                        let meta = m.meta();
                        if !meta.global || hidden.iter().any(|h| h == meta.id) || platform::find_program(meta.program).is_none() {
                            continue;
                        }
                        let Ok(mut pkgs) = m.outdated(&Scope::default()).await else { continue };
                        let settings = state.store.lock().await.data.settings.clone();
                        for p in &mut pkgs {
                            p.held = settings.is_held(meta.id, None, p);
                        }
                        if settings.security_check {
                            security::annotate(&state.http, meta.id, &mut pkgs).await;
                        }
                        let new = pkgs
                            .iter()
                            .filter(|p| !p.held)
                            .filter(|p| announced.insert(format!("{}:{}@{}", meta.id, p.id, p.latest.as_deref().unwrap_or(""))))
                            .collect::<Vec<_>>();
                        let urgent = new.iter().filter(|p| p.security.as_ref().is_some_and(|s| !s.fixes.is_empty())).count();
                        let new = new.len();
                        if new > 0 {
                            fresh.push(if urgent > 0 {
                                format!("{new} from {} ({urgent} fixing a security problem)", meta.name)
                            } else if meta.system {
                                format!("{} ({new})", meta.name)
                            } else {
                                format!("{new} from {}", meta.name)
                            });
                        }
                        let _ = handle.emit("background-outdated", BackgroundOutdated { manager: meta.id.into(), packages: pkgs });
                    }
                }
                if notify_on && !fresh.is_empty() {
                    let title = if fresh.len() == 1 { "Update ready" } else { "Updates ready" };
                    notify(&handle, title, fresh.join(", ")).await;
                }
                for (host, n) in limited {
                    // In front of the user, the window says it.
                    let seen = handle.get_webview_window("main").is_some_and(|w| cfg!(desktop) && w.is_focused().unwrap_or(false));
                    let said = limited_said.get(&host).is_some_and(|t| store::now().saturating_sub(*t) < 24 * 3600);
                    if notify_on && !seen && !said {
                        limited_said.insert(host.clone(), store::now());
                        notify_limited(&handle, &state, &host, n).await;
                    }
                }
            }
            opened = tokio::time::timeout(std::time::Duration::from_secs(300), state.opened.notified()).await.is_ok();
        }
    });
}

/// `pakyard --mcp` (desktop).
// ── pls: the command line and its shortcuts ─────────────────────────────────────────

#[cfg(desktop)]
#[tauri::command]
fn cli_status(name: Option<String>) -> cli::setup::Status {
    cli::setup::status(name.as_deref().unwrap_or("pls"))
}

#[cfg(desktop)]
#[tauri::command]
fn cli_install(name: String) -> Res<cli::setup::Status> {
    cli::setup::install(name.trim())
}

#[cfg(desktop)]
#[tauri::command]
fn cli_remove() -> Res<cli::setup::Status> {
    cli::setup::remove()?;
    Ok(cli::setup::status("pls"))
}

#[cfg(desktop)]
#[tauri::command]
fn shortcuts_list() -> Vec<shortcuts::Shortcut> {
    shortcuts::load()
}

#[cfg(desktop)]
#[tauri::command]
fn shortcut_add(name: String, target: String, dir: Option<String>) -> Res<Vec<shortcuts::Shortcut>> {
    let home = PathBuf::from(platform::home_dir().unwrap_or_default());
    shortcuts::bind(name.trim(), &target, dir, &home).map_err(err)?;
    Ok(shortcuts::load())
}

#[cfg(desktop)]
#[tauri::command]
fn shortcut_remove(name: String) -> Res<Vec<shortcuts::Shortcut>> {
    shortcuts::unbind(&name).map_err(err)?;
    Ok(shortcuts::load())
}

/// `pls …` (or `pakyard pls …`): the command line, without the window. Returns the exit code.
pub fn pls(args: Vec<String>) -> i32 {
    #[cfg(desktop)]
    return cli::main(args);
    #[allow(unreachable_code)]
    {
        let _ = args;
        1
    }
}

pub fn serve_mcp() {
    #[cfg(desktop)]
    agents::mcp::serve();
}

/// Apps agents asked to track (`track_app`), waiting in the inbox: add them to the list.
async fn merge_inbox(handle: &AppHandle, state: &AppState) {
    #[cfg(desktop)]
    {
        let path = agents::mcp::inbox_path();
        let Ok(text) = tokio::fs::read_to_string(&path).await else { return };
        let _ = tokio::fs::remove_file(&path).await;
        let Ok(items) = serde_json::from_str::<Vec<agents::mcp::InboxApp>>(&text) else { return };
        let mut new_ids = vec![];
        let mut changed = false;
        {
            let mut s = state.store.lock().await;
            for it in items {
                if it.apply_hold(&mut s.data) {
                    changed = true;
                    continue;
                }
                let Ok(repo) = sources::parse(&it.url) else { continue };
                if let Some(i) = s.data.apps.iter().position(|a| a.repo == repo) {
                    // Already tracked: `pls` installed a version, or asked to stop tracking.
                    if it.remove {
                        s.data.apps.remove(i);
                    } else if it.installed_version.is_some() {
                        let a = &mut s.data.apps[i];
                        a.installed_version = it.installed_version;
                        a.installed_path = it.installed_path.or(a.installed_path.take());
                        a.previous = it.previous;
                        a.options.skip_version = it.skip_version;
                        a.last_error = None;
                    }
                    changed = true;
                    continue;
                }
                if it.remove {
                    continue;
                }
                let id = store::new_id();
                new_ids.push(id.clone());
                s.data.apps.push(TrackedApp {
                    id,
                    name: it.name.unwrap_or_else(|| repo.name().to_string()),
                    repo,
                    installed_version: it.installed_version,
                    latest: None,
                    ahead: None,
                    options: AppOptions { track_only: it.track_only, ..Default::default() },
                    last_checked: None,
                    last_error: None,
                    installed_path: it.installed_path,
                    added_at: store::now(),
                    previous: None,
                });
            }
            let _ = s.save();
        }
        changed |= !new_ids.is_empty();
        if !new_ids.is_empty() {
            let _ = check_apps(handle, state, Some(new_ids)).await;
        }
        if changed {
            let _ = handle.emit("apps-changed", ());
        }
    }
    let _ = (handle, state);
}

// ── Discover and the launcher ────────────────────────────────────────────────────────

/// Every app list that's turned on, resolved for this system; `force` fetches them again.
#[tauri::command]
async fn catalog_get(state: St<'_>, force: bool) -> Res<Vec<catalog::Catalog>> {
    let (official, custom) = {
        let s = state.store.lock().await;
        (s.data.settings.catalogs_official, s.data.settings.catalogs.clone())
    };
    Ok(catalog::load(&state.http, official, &custom, force).await)
}

/// Checks a list someone wants to add: its name and how many apps it has.
#[tauri::command]
async fn catalog_probe(state: St<'_>, input: String) -> Res<serde_json::Value> {
    let (name, apps) = catalog::probe(&state.http, &input).await?;
    Ok(serde_json::json!({ "name": name, "apps": apps }))
}

/// A list from a file someone picked: keeps a copy and returns where, to add to the settings.
#[tauri::command]
async fn catalog_save_file(path: String) -> Res<String> {
    let text = tokio::fs::read_to_string(&path).await.map_err(|e| format!("Couldn't read {path}: {e}"))?;
    catalog::save_file(&path, &text)
}

/// Clears what's kept of a list that was removed from the settings.
#[tauri::command]
async fn catalog_forget(input: String) -> Res<()> {
    catalog::forget(&input);
    Ok(())
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Have {
    /// How it's installed: a source kind ("brew", "release", …), or None when it was only
    /// found on disk.
    via: Option<String>,
    version: Option<String>,
    path: Option<String>,
    /// The tracked app, for a release.
    app_id: Option<String>,
    /// Android: its package, to open it.
    package: Option<String>,
    /// The app found on disk is named exactly like this one (not just close), so it's safe
    /// to offer moving it to the Trash.
    exact: bool,
}

/// What's installed among the Discover apps, by app key: through which source, and where.
#[tauri::command]
async fn catalog_status(handle: AppHandle, state: St<'_>) -> Res<std::collections::HashMap<String, Have>> {
    let (official, custom, tracked) = {
        let s = state.store.lock().await;
        (s.data.settings.catalogs_official, s.data.settings.catalogs.clone(), s.data.apps.clone())
    };
    let cats = catalog::load(&state.http, official, &custom, false).await;
    let apps: Vec<&catalog::App> = cats.iter().flat_map(|c| c.lists.iter().flat_map(|l| l.apps.iter())).collect();
    let mut wanted: Vec<&'static str> = vec![];
    for a in &apps {
        for r in a.routes.iter().filter(|r| r.available && r.action == "install") {
            if let Some(m) = catalog::manager_of(&r.kind) {
                if !wanted.contains(&m) {
                    wanted.push(m);
                }
            }
        }
    }
    let lists = futures_util::future::join_all(wanted.iter().map(|m| async move {
        let list = match managers::get(m) {
            Some(mm) => mm.list(&Scope::default()).await.unwrap_or_default(),
            None => vec![],
        };
        (*m, list)
    }))
    .await;
    #[cfg(desktop)]
    let found = {
        let names: Vec<(String, Vec<String>)> = apps.iter().filter(|a| a.supported && a.launcher).map(|a| (a.key.clone(), vec![a.name.clone(), a.id.clone()])).collect();
        tokio::task::spawn_blocking(move || launch::locate_all(&names)).await.unwrap_or_default()
    };
    let mut out = std::collections::HashMap::new();
    for a in apps {
        let mut h = Have::default();
        for r in &a.routes {
            if r.kind == "release" || r.kind == "repo" {
                let Ok(repo) = sources::parse(&r.id) else { continue };
                if let Some(t) = tracked.iter().find(|t| t.repo.host == repo.host && t.repo.path.eq_ignore_ascii_case(&repo.path)) {
                    h.app_id = Some(t.id.clone());
                    if t.installed_version.is_some() {
                        h.via = Some("release".into());
                        h.version = t.installed_version.clone();
                        h.path = t.installed_path.clone();
                        h.package = t.options.android_package.clone();
                        break;
                    }
                }
            } else if r.kind == "play" {
                #[cfg(target_os = "android")]
                {
                    use tauri_plugin_apk::ApkExt;
                    if let Ok(info) = handle.apk().package_info(&r.id) {
                        if info.installed {
                            h.via = Some("play".into());
                            h.version = info.version_name.clone();
                            h.package = Some(r.id.clone());
                            break;
                        }
                    }
                }
            } else if let Some(m) = catalog::manager_of(&r.kind) {
                let want = r.id.rsplit('/').next().unwrap_or(&r.id).to_ascii_lowercase();
                if let Some((_, l)) = lists.iter().find(|(x, _)| *x == m) {
                    if let Some(p) = l.iter().find(|p| p.id.eq_ignore_ascii_case(&want) || p.id.eq_ignore_ascii_case(&r.id)) {
                        h.via = Some(r.kind.clone());
                        h.version = p.version.clone();
                        break;
                    }
                }
            }
        }
        #[cfg(desktop)]
        if h.path.is_none() {
            h.path = found.get(&a.key).cloned();
            h.exact = h.path.as_deref().is_some_and(|p| launch::named_exactly(std::path::Path::new(p), &[a.name.as_str(), a.id.as_str()]));
        }
        if h.via.is_some() || h.path.is_some() || h.app_id.is_some() {
            out.insert(a.key.clone(), h);
        }
    }
    let _ = handle;
    Ok(out)
}

/// Moves an app found on disk (not installed through Pakyard or a package manager) to the
/// Trash, from Discover. Only an app bundle in an Applications folder.
#[tauri::command]
async fn app_trash(path: String) -> Res<()> {
    #[cfg(target_os = "macos")]
    {
        let p = PathBuf::from(&path);
        let home_apps = dirs::home_dir().map(|h| h.join("Applications"));
        let in_apps = p.parent().is_some_and(|d| d == std::path::Path::new("/Applications") || Some(d) == home_apps.as_deref());
        if !(in_apps && p.extension().is_some_and(|e| e == "app") && p.is_dir()) {
            return Err("Pakyard only moves apps in an Applications folder to the Trash".into());
        }
        return launch::trash(&path);
    }
    #[allow(unreachable_code)]
    {
        let _ = path;
        Err("Remove it the usual way for this system".into())
    }
}

/// Opens an installed app: from `path` when it's still there, otherwise wherever one of
/// `names` is found. Android opens `package`. Returns where it was opened from.
#[tauri::command]
async fn app_open(handle: AppHandle, path: Option<String>, names: Vec<String>, package: Option<String>) -> Res<Option<String>> {
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        let pkg = package.ok_or("Pakyard doesn't know this app's package")?;
        handle.apk().launch(&pkg).map_err(err)?;
        let _ = (path, names);
        return Ok(None);
    }
    #[cfg(desktop)]
    {
        let _ = (&handle, &package);
        let p = path.map(PathBuf::from).filter(|p| p.exists()).or_else(|| {
            let n: Vec<&str> = names.iter().map(String::as_str).collect();
            launch::locate(&n)
        });
        let p = p.ok_or_else(|| format!("Couldn't find {} on this computer", names.first().map(String::as_str).unwrap_or("it")))?;
        launch::open(&p)?;
        return Ok(Some(p.to_string_lossy().into_owned()));
    }
    #[allow(unreachable_code)]
    {
        let _ = (handle, path, names, package);
        Err("Opening apps isn't supported here".into())
    }
}

/// Opens a launcher item (an app, or a command), remembering where an app was found.
pub(crate) async fn open_launcher_item(app: &AppHandle, key: &str) -> Result<(), String> {
    let it = read_settings(app, |s| s.launcher.iter().find(|x| x.key == key).cloned()).await.ok_or("That app isn't in the launcher any more")?;
    #[cfg(desktop)]
    {
        if let Some(line) = it.command.as_deref().filter(|c| !c.trim().is_empty()) {
            return launch::run_command(line, it.dir.as_deref(), it.terminal, &it.name);
        }
        let found = it.path.as_deref().map(PathBuf::from).filter(|p| p.exists()).or_else(|| {
            let mut names: Vec<&str> = vec![it.name.as_str()];
            names.extend(it.names.iter().map(String::as_str));
            launch::locate(&names)
        });
        let p = found.ok_or_else(|| format!("Couldn't find {} on this computer", it.name))?;
        launch::open(&p)?;
        let p = p.to_string_lossy().into_owned();
        if it.path.as_deref() != Some(p.as_str()) {
            with_settings(app, |s| {
                if let Some(x) = s.launcher.iter_mut().find(|x| x.key == it.key) {
                    x.path = Some(p);
                }
            })
            .await;
        }
        return Ok(());
    }
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        let pkg = it.package.ok_or("Pakyard doesn't know this app's package")?;
        return app.apk().launch(&pkg).map_err(err);
    }
    #[allow(unreachable_code)]
    {
        let _ = it;
        Err("Opening apps isn't supported here".into())
    }
}

#[tauri::command]
async fn launcher_open(app: AppHandle, key: String) -> Res<()> {
    open_launcher_item(&app, &key).await
}

/// macOS: whether Pakyard may have Finder move apps to the Trash; None on other systems and in
/// the store edition, which removes nothing. `ask` shows macOS's question if it's still open.
#[tauri::command]
async fn mac_permission(ask: bool) -> Res<Option<&'static str>> {
    #[cfg(target_os = "macos")]
    if EDITION != "store" {
        return tokio::task::spawn_blocking(move || Some(permissions::finder(ask))).await.map_err(err);
    }
    let _ = ask;
    Ok(None)
}

/// Opens the System Settings page for one of Pakyard's permissions ("finder" or "apps").
#[tauri::command]
async fn mac_permission_open(handle: AppHandle, which: String) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    let url = permissions::pane(&which).ok_or("Unknown permission")?;
    handle.opener().open_url(url, None::<&str>).map_err(err)
}

/// Android: whether Pakyard may install apps, and the settings screen that allows it.
#[tauri::command]
async fn install_permission(handle: AppHandle, ask: bool) -> Res<bool> {
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        if ask {
            handle.apk().allow_installs().map_err(err)?;
        }
        return handle.apk().can_install().map_err(err);
    }
    #[allow(unreachable_code)]
    {
        let _ = (handle, ask);
        Ok(true)
    }
}

/// Fetches app lists that are a day old, then tells the window.
fn spawn_catalog_refresh(handle: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        loop {
            let (official, custom) = {
                let s = state.store.lock().await;
                (s.data.settings.catalogs_official, s.data.settings.catalogs.clone())
            };
            if (official || !custom.is_empty()) && catalog::stale(official, &custom) {
                catalog::load(&state.http, official, &custom, false).await;
                let _ = handle.emit("catalog-changed", ());
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            desktop::show_main(app);
        }));
    }
    #[cfg(desktop)]
    {
        #[cfg(not(feature = "store"))]
        {
            builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
        }
        builder = builder
            .plugin(tauri_plugin_process::init())
            .plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                Some(vec![desktop::HIDDEN_ARG]),
            ));
    }
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_apk::init())
        .setup(|app| {
            // Work out the shell PATH off the main thread, before anyone needs it.
            std::thread::spawn(|| {
                let _ = platform::search_path();
            });
            let dir = app.path().app_data_dir()?;
            catalog::set_dir(dir.clone());
            history::set_dir(dir.clone());
            let state = Arc::new(AppState { store: Mutex::new(Store::load(dir)), http: sources::client(), opened: Default::default() });
            app.manage(state.clone());
            spawn_background_checks(app.handle().clone(), state.clone());
            spawn_catalog_refresh(app.handle().clone(), state.clone());
            tauri::async_runtime::spawn(updates::run(app.handle().clone()));
            {
                let (h, st) = (app.handle().clone(), state.clone());
                tauri::async_runtime::spawn(async move { android_schedule(&h, &st).await });
            }
            #[cfg(desktop)]
            {
                follow_notification_clicks(app.handle());
                agents::refresh_skills();
                cli::setup::refresh();
                let settings = state.store.blocking_lock().data.settings.clone();
                desktop::create_tray(app.handle(), &settings)?;
                #[cfg(not(feature = "store"))]
                popover::create(app.handle())?;
                #[cfg(target_os = "macos")]
                desktop::app_menu(app.handle())?;
                desktop::set_autostart(app.handle(), settings.launch_at_login);
                if desktop::started_hidden() && settings.tray {
                    desktop::hide_main(app.handle());
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(desktop)]
            if window.label() == "popover" {
                if let tauri::WindowEvent::Focused(false) = event {
                    popover::blurred(window.app_handle());
                }
                return;
            }
            // With the tray on, closing the window leaves Pakyard running in the menu bar.
            #[cfg(desktop)]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                if desktop::tray_on(app) {
                    api.prevent_close();
                    desktop::hide_main(app);
                }
            }
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            app_preview,
            app_add,
            apps_check,
            app_remove,
            app_uninstall,
            app_edit,
            app_install,
            app_versions,
            app_go_back,
            history_get,
            setup_save,
            setup_open,
            setup_apply,
            #[cfg(desktop)]
            cleanup_scan,
            #[cfg(desktop)]
            cleanup_run,
            history_clear,
            app_reveal,
            managers_detect,
            pm_list,
            pm_outdated,
            pm_search,
            pm_run,
            pm_sources,
            pm_details,
            catalog_get,
            popover_state,
            popover_do,
            popover_hide,
            popover_fit,
            launcher_open,
            popover_layout,
            rattleboard_detect,
            rattleboard_connect,
            rattleboard_test,
            rattleboard_disconnect,
            rattleboard_status,
            app_icon,
            catalog_probe,
            catalog_save_file,
            catalog_forget,
            catalog_status,
            app_open,
            app_trash,
            mac_permission,
            mac_permission_open,
            install_permission,
            workspace_add,
            workspace_remove,
            project_check,
            settings_save,
            export_data,
            import_data,
            import_path,
            import_url,
            shared_take,
            app_opened,
            phone_apps,
            phone_find,
            play_open,
            fdroid_search,
            widget_add,
            github_status,
            export_to,
            open_url,
            set_update_count,
            token_test,
            #[cfg(desktop)]
            cli_status,
            #[cfg(desktop)]
            cli_install,
            #[cfg(desktop)]
            cli_remove,
            #[cfg(desktop)]
            shortcuts_list,
            #[cfg(desktop)]
            shortcut_add,
            #[cfg(desktop)]
            shortcut_remove,
            #[cfg(desktop)]
            agents::agents_list,
            #[cfg(desktop)]
            agents::agents_preview,
            #[cfg(desktop)]
            agents::agents_apply,
            open_system_updates,
            second_screen,
            self_info,
            updates::check_for_updates,
            updates::update_notes,
            updates::release_history,
            updates::install_update,
            updates::restart_updated,
            updates::open_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Pakyard");
}

#[cfg(test)]
mod check_tests {
    use super::*;

    #[test]
    fn stores_by_installer() {
        assert_eq!(installer_kind("com.android.vending"), "play");
        assert_eq!(installer_kind("org.fdroid.fdroid"), "fdroid");
        assert_eq!(installer_kind("com.google.android.packageinstaller"), "other");
        assert_eq!(installer_kind(""), "other");
    }

    #[test]
    fn offers_the_newest_release_with_a_download_here() {
        use platform::{Arch, Os, Platform};
        let phone = Platform { os: Os::Android, arch: Arch::Aarch64 };
        let rel = |v: &str, pre: bool, files: &[&str]| -> Release {
            let assets: Vec<_> = files.iter().map(|f| serde_json::json!({ "name": f, "url": "", "size": 0 })).collect();
            serde_json::from_value(serde_json::json!({ "tag": v, "version": v, "title": v, "notes": "", "published_at": null, "publishedAt": null, "prerelease": pre, "html_url": "", "htmlUrl": "", "assets": assets })).unwrap()
        };
        let all = [rel("2.0", false, &["a.dmg"]), rel("1.9", true, &["a.apk"]), rel("1.8", false, &["a.apk"]), rel("1.7", false, &["a.apk", "b-fdroid.apk"])];
        let pick = |rels: &[Release], o: AppOptions| {
            let (r, ahead) = offered(phone, rels, &o);
            (r.unwrap().version, ahead)
        };
        let some = |v: &str| Some(v.to_string());
        assert_eq!(pick(&all, Default::default()), ("1.8".into(), some("2.0")));
        assert_eq!(pick(&all, AppOptions { prereleases: true, ..Default::default() }), ("1.9".into(), some("2.0")));
        assert_eq!(pick(&all, AppOptions { asset_filter: some("fdroid"), ..Default::default() }), ("1.7".into(), some("2.0")));
        assert_eq!(pick(&all, AppOptions { track_only: true, ..Default::default() }), ("2.0".into(), None));
        assert_eq!(pick(&all[2..], Default::default()), ("1.8".into(), None));
        // Nothing for this device anywhere: the newest, as before.
        assert_eq!(pick(&all[..1], Default::default()), ("2.0".into(), None));
    }

    #[test]
    fn checks_on_schedule_and_on_open() {
        let now = 1_000_000;
        let ago = |secs: u64| now - secs;
        assert!(check_due(now, 0, 6, false), "never checked");
        assert!(check_due(now, ago(6 * 3600), 6, false));
        assert!(!check_due(now, ago(3600), 6, false));
        assert!(check_due(now, ago(3600), 6, true), "opened, an hour later");
        assert!(!check_due(now, ago(60), 6, true), "opened again a minute later");
        assert!(check_due(now, ago(3600), 0, true), "no schedule, but opened");
        assert!(!check_due(now, ago(90 * 3600), 0, false), "no schedule");
    }
}

#[cfg(test)]
mod running_tests {
    use super::Running;

    #[test]
    fn a_second_change_to_the_same_thing_waits() {
        let a = Running::claim("cargo-test", None, Some("ripgrep".into())).unwrap();
        assert!(Running::claim("cargo-test", None, Some("ripgrep".into())).is_err(), "same package twice");
        assert!(Running::claim("cargo-test", None, None).is_err(), "update all while one package updates");
        let b = Running::claim("cargo-test", None, Some("bat".into())).unwrap();
        let elsewhere = Running::claim("cargo-test", Some(std::path::Path::new("/p")), None).unwrap();
        drop((a, b, elsewhere));
        let all = Running::claim("cargo-test", None, None).unwrap();
        assert!(Running::claim("cargo-test", None, Some("bat".into())).is_err(), "a package while everything updates");
        drop(all);
        assert!(Running::claim("cargo-test", None, Some("ripgrep".into())).is_ok(), "free again once it exits");
    }
}
