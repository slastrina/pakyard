//! Downloading a release asset and installing it the way this OS expects.

use crate::exec::{self, Cmd, Out};
use crate::sources::Asset;
use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tauri::{Emitter, Manager};
use tokio::io::AsyncWriteExt;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub app: String,
    pub stage: &'static str,
    pub received: u64,
    pub total: u64,
}

/// A request for a release's file, with the token if it belongs to that host.
fn request(http: &reqwest::Client, link: &str, repo: &crate::sources::Repo, token: Option<&str>) -> reqwest::RequestBuilder {
    let req = http.get(link);
    // Tokens only go to the host that issued them (private release files).
    let Some(t) = token.filter(|t| !t.is_empty()) else { return req };
    let host = url::Url::parse(link).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    match repo.kind {
        crate::sources::SourceKind::Github if host == "github.com" || host == "api.github.com" => req.bearer_auth(t),
        crate::sources::SourceKind::Gitlab if host == repo.host => req.header("PRIVATE-TOKEN", t),
        crate::sources::SourceKind::Forgejo if host == repo.host => req.header("Authorization", format!("token {t}")),
        _ => req,
    }
}

/// The SHA-256 published for a file: from the host's own record, or from a checksum file in
/// the same release ("app.dmg.sha256", "SHA256SUMS", "checksums.txt").
async fn published_sum(http: &reqwest::Client, asset: &Asset, release: &[Asset], repo: &crate::sources::Repo, token: Option<&str>) -> Option<String> {
    if let Some(s) = &asset.sha256 {
        return Some(s.clone());
    }
    let list = sum_file(&asset.name, release)?;
    let r = request(http, &list.url, repo, token).send().await.ok()?.error_for_status().ok()?;
    if r.content_length().is_some_and(|n| n > 1_000_000) {
        return None;
    }
    find_sum(&r.text().await.ok()?, &asset.name)
}

fn sum_file<'a>(name: &str, release: &'a [Asset]) -> Option<&'a Asset> {
    let own = [".sha256", ".sha256sum", ".sha256.txt"].map(|x| format!("{name}{x}"));
    release.iter().find(|a| own.contains(&a.name)).or_else(|| {
        release.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            let list = n.contains("sha256sum") || n.contains("checksums") || n == "sha256.txt";
            // "app-linux.sha256sum" is some other file's.
            let other = release.iter().any(|o| o.name != a.name && a.name.starts_with(&format!("{}.", o.name)));
            list && !other && ![".sig", ".asc", ".minisig", ".pem", ".json", ".sha512"].iter().any(|e| n.ends_with(e))
        })
    })
}

/// Reads "hash  name", "hash *name", "SHA256 (name) = hash", or a file with only a hash in it.
fn find_sum(text: &str, name: &str) -> Option<String> {
    let is_sum = |w: &str| w.len() == 64 && w.chars().all(|c| c.is_ascii_hexdigit());
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    for l in &lines {
        let Some(sum) = l.split_whitespace().find(|w| is_sum(w)) else { continue };
        let rest = l.replace(sum, "");
        let file = rest.trim().trim_start_matches("SHA256").trim_end_matches('=').trim().trim_matches(|c| c == '(' || c == ')').trim_start_matches('*').trim();
        if file.rsplit(['/', '\\']).next() == Some(name) {
            return Some(sum.to_ascii_lowercase());
        }
    }
    match lines.as_slice() {
        [one] if is_sum(one) => Some(one.to_ascii_lowercase()),
        _ => None,
    }
}

/// Where downloads wait while they're installed.
pub fn downloads_dir(out: Out<'_>) -> Result<PathBuf> {
    Ok(match out {
        Out::Window(app) => app.path().app_cache_dir()?,
        Out::Terminal => dirs::cache_dir().ok_or_else(|| anyhow!("No cache folder"))?.join("com.iokig.pakyard"),
    }
    .join("downloads"))
}

/// A line in the activity log (or the terminal).
fn say(out: Out<'_>, task: &str, line: &str) {
    match out {
        Out::Window(app) => {
            let _ = app.emit("task", exec::TaskEvent { task: task.into(), line: Some(line.into()), done: false, ok: true, warn: false });
        }
        Out::Terminal => eprintln!("  {line}"),
    }
}

/// Downloads a release's file and checks it against the SHA-256 published for it, when there
/// is one. `release` is every file in the release (one of them may list the checksums).
#[allow(clippy::too_many_arguments)]
pub async fn download(
    out: Out<'_>,
    task: &str,
    app_id: &str,
    http: &reqwest::Client,
    asset: &Asset,
    release: &[Asset],
    repo: &crate::sources::Repo,
    token: Option<&str>,
) -> Result<PathBuf> {
    let dir = downloads_dir(out)?;
    tokio::fs::create_dir_all(&dir).await?;
    let safe: String = asset
        .name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || ".-_+".contains(c) { c } else { '_' })
        .collect();
    let path = dir.join(safe);

    let want = published_sum(http, asset, release, repo, token).await;
    let req = request(http, &asset.url, repo, token).timeout(std::time::Duration::from_secs(60 * 30));
    let resp = req.send().await.context("Couldn't start the download")?;
    if !resp.status().is_success() {
        bail!("The download failed ({})", resp.status());
    }
    let length = resp.content_length();
    let total = length.unwrap_or(asset.size);
    let mut sum = Sha256::new();
    let mut file = tokio::fs::File::create(&path).await?;
    let mut received = 0u64;
    let mut last = std::time::Instant::now();
    let mut body = resp.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.context("The download was interrupted")?;
        file.write_all(&chunk).await?;
        sum.update(&chunk);
        received += chunk.len() as u64;
        if last.elapsed().as_millis() > 120 {
            last = std::time::Instant::now();
            progress(out, app_id, "download", received, total);
        }
    }
    file.flush().await?;
    drop(file);
    let got: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let bad = if length.is_some_and(|n| n != received) {
        Some("The download stopped early. Nothing was installed: try again.".to_string())
    } else {
        want.as_ref().filter(|w| **w != got).map(|w| {
            format!("{} isn't the file that was published: its checksum doesn't match, so it was deleted and nothing was installed. Try again; if it keeps happening, tell the app's developer. (expected {}…, got {}…)", asset.name, &w[..12.min(w.len())], &got[..12])
        })
    };
    if let Some(why) = bad {
        let _ = tokio::fs::remove_file(&path).await;
        bail!(why);
    }
    say(out, task, if want.is_some() { "Checksum matches the one published with the release." } else { "This release publishes no checksum to compare with." });
    progress(out, app_id, "install", received, total);
    Ok(path)
}

fn progress(out: Out<'_>, app_id: &str, stage: &'static str, received: u64, total: u64) {
    match out {
        Out::Window(app) => {
            let _ = app.emit("progress", Progress { app: app_id.into(), stage, received, total });
        }
        Out::Terminal if stage == "download" && total > 0 => {
            use std::io::Write;
            let mb = |b: u64| b as f64 / 1_048_576.0;
            eprint!("\r  {:>3}%  {:.1} of {:.1} MB", received * 100 / total, mb(received), mb(total));
            let _ = std::io::stderr().flush();
        }
        Out::Terminal if stage == "install" => eprintln!(),
        Out::Terminal => {}
    }
}

/// What an install did, so the app list can remember it.
pub struct Installed {
    pub path: Option<String>,
    /// Android: the package the APK installs, read from the archive.
    pub android_package: Option<String>,
    /// True when the OS installer took over (the user finishes in its window).
    pub handed_off: bool,
    /// The copy this one replaced, when it was kept.
    pub previous: Option<String>,
}

impl Installed {
    fn plain(handed_off: bool) -> Installed {
        Installed { path: None, android_package: None, handed_off, previous: None }
    }
}

/// How to install.
#[derive(Default, Clone)]
pub struct Options {
    /// Keep the copy that's replaced.
    pub keep: bool,
    /// Nobody's there to click: refuse anything that would open an installer.
    pub quiet: bool,
    /// Where the installed copy is, when Pakyard knows.
    pub at: Option<PathBuf>,
    /// Going to an older version on purpose (deb and rpm refuse otherwise, and
    /// Android has to uninstall the newer one first).
    #[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
    pub downgrade: bool,
}

/// Can this file be installed without anyone clicking anything?
pub fn silent(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    match crate::platform::current().os {
        crate::platform::Os::Macos => [".dmg", ".zip", ".tar.gz", ".tgz"].iter().any(|e| n.ends_with(e)),
        crate::platform::Os::Linux => n.ends_with(".appimage") || n.ends_with(".flatpak"),
        _ => false,
    }
}

/// Is the app at this path open?
pub fn is_running(path: &str) -> bool {
    if cfg!(any(windows, mobile)) || path.is_empty() {
        return false;
    }
    let inside = if path.ends_with(".app") { format!("{path}/Contents/") } else { path.to_string() };
    std::process::Command::new("pgrep").args(["-f", &regex::escape(&inside)]).output().is_ok_and(|o| o.status.success())
}

/// Where replaced copies are kept: one for each app.
pub fn previous_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_default().join("com.iokig.pakyard").join("previous")
}

/// Puts `staged` where `dest` is. The old copy is only moved aside, and goes back if anything
/// fails, so there's always one working copy. Returns where the old one was kept.
fn swap_in(staged: &Path, dest: &Path, keep_in: Option<&Path>) -> Result<Option<PathBuf>> {
    let name = dest.file_name().ok_or_else(|| anyhow!("Odd app name"))?.to_string_lossy().into_owned();
    if !dest.exists() {
        std::fs::rename(staged, dest).with_context(|| format!("Couldn't put the new copy at {}", dest.display()))?;
        return Ok(None);
    }
    // Beside it first: a rename on the same disk either happens or doesn't.
    let aside = dest.with_file_name(format!(".{name}.pakyard-old"));
    remove(&aside);
    std::fs::rename(dest, &aside).with_context(|| format!("Couldn't move the installed copy of {name} aside, so it was left as it is"))?;
    if let Err(e) = std::fs::rename(staged, dest) {
        let _ = std::fs::rename(&aside, dest);
        return Err(anyhow!("Couldn't put the new copy at {}: {e}. The old one is still there.", dest.display()));
    }
    let kept = keep_in.and_then(|dir| {
        std::fs::create_dir_all(dir).ok()?;
        // Not ".app", or macOS would offer the old copy to open files with.
        let kept = dir.join(format!("{name}.previous"));
        remove(&kept);
        std::fs::rename(&aside, &kept).ok()?;
        Some(kept)
    });
    if kept.is_none() {
        remove(&aside);
    }
    Ok(kept)
}

fn remove(p: &Path) {
    let _ = if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
}

/// Puts the kept copy back over the installed one, which is deleted.
pub fn go_back(kept: &Path, dest: &Path) -> Result<()> {
    if !kept.exists() {
        bail!("The earlier copy isn't there any more");
    }
    let staged = dest.with_file_name(format!(".{}.pakyard-new", dest.file_name().unwrap_or_default().to_string_lossy()));
    remove(&staged);
    std::fs::rename(kept, &staged).context("Couldn't move the earlier copy back")?;
    if let Err(e) = swap_in(&staged, dest, None) {
        let _ = std::fs::rename(&staged, kept);
        return Err(e);
    }
    Ok(())
}

pub async fn install(out: Out<'_>, task: &str, file: &Path, display_name: &str, opts: &Options) -> Result<Installed> {
    let done = install_file(out, task, file, display_name, opts).await?;
    // Finished with: only a file the user still has to open is kept.
    if !done.handed_off && !cfg!(target_os = "android") {
        remove(file);
        remove(&file.with_extension("unpacked"));
    }
    if !opts.quiet && done.path.as_deref().is_some_and(|p| !done.handed_off && is_running(p)) {
        say(out, task, &format!("{display_name} is open: quit and reopen it to use the new version."));
    }
    Ok(done)
}

/// Android never puts an older version over a newer one, so the newer one is uninstalled first
/// (Android asks). Only once the older one is here and can be installed.
#[cfg(target_os = "android")]
async fn android_make_way(out: Out<'_>, task: &str, app: &tauri::AppHandle, file: &Path, display_name: &str) -> Result<()> {
    use tauri_plugin_apk::ApkExt;
    let old = app.apk().archive_info(&file.to_string_lossy()).map_err(|e| anyhow!("{e}"))?;
    let pkg = old.package_name.ok_or_else(|| anyhow!("The downloaded APK can't be read, so {display_name} was left as it is"))?;
    let now = app.apk().package_info(&pkg).map_err(|e| anyhow!("{e}"))?;
    if !now.installed || old.version_code >= now.version_code {
        return Ok(());
    }
    if pkg == app.config().identifier {
        bail!("Pakyard can't uninstall itself to go back: download the older version from its releases page");
    }
    if !app.apk().can_install().unwrap_or(true) {
        app.apk().allow_installs().map_err(|e| anyhow!("{e}"))?;
        bail!("Allow Pakyard to install apps in the screen that just opened, then try again. {display_name} was left as it is.");
    }
    say(out, task, &format!("Uninstalling the newer {display_name} first"));
    if !app.apk().uninstall_wait(&pkg).await.map_err(|e| anyhow!("{e}"))? {
        bail!("The newer version wasn't uninstalled, so it was left as it is");
    }
    Ok(())
}

async fn install_file(out: Out<'_>, task: &str, file: &Path, display_name: &str, opts: &Options) -> Result<Installed> {
    if opts.quiet && !silent(&file.to_string_lossy()) {
        bail!("{display_name} needs you to finish its installer: update it from the Updates page");
    }
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let _ = (task, display_name, opts);

    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        if !name.ends_with(".apk") {
            bail!("Only APK files install on Android");
        }
        let Out::Window(app) = out else { bail!("Installing needs the Pakyard app on Android") };
        if opts.downgrade {
            android_make_way(out, task, app, file, display_name).await?;
        }
        let r = app.apk().install(&file.to_string_lossy()).map_err(|e| anyhow!("{e}"))?;
        return Ok(Installed { path: None, android_package: r.package_name, handed_off: true, previous: None });
    }

    #[cfg(target_os = "macos")]
    {
        if name.ends_with(".dmg") {
            return mac_dmg(out, task, file, opts).await;
        }
        if name.ends_with(".pkg") {
            open_with_os(out, file)?;
            return Ok(Installed::plain(true));
        }
        if name.ends_with(".zip") || name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            return mac_archive(out, task, file, opts).await;
        }
    }

    #[cfg(windows)]
    {
        if name.ends_with(".msi") {
            exec::stream(out, task, &Cmd::new("msiexec", &["/i", &file.to_string_lossy(), "/passive", "/norestart"])).await?;
            return Ok(Installed::plain(false));
        }
        if name.ends_with(".exe") {
            // Installers bring their own UI (and UAC prompt).
            std::process::Command::new(file).spawn().context("Couldn't start the installer")?;
            return Ok(Installed::plain(true));
        }
        if name.ends_with(".msix") || name.ends_with(".msixbundle") || name.ends_with(".appx") {
            open_with_os(out, file)?;
            return Ok(Installed::plain(true));
        }
    }

    #[cfg(target_os = "linux")]
    {
        let path = file.to_string_lossy().to_string();
        if name.ends_with(".appimage") {
            return linux_appimage(file, display_name, opts).await;
        }
        if name.ends_with(".deb") {
            let tool = if crate::platform::find_program("apt-get").is_some() { "apt-get" } else { "dpkg" };
            let cmd = if tool == "apt-get" {
                Cmd::new("apt-get", &["install", "-y", &path]).args_if(opts.downgrade, &["--allow-downgrades"]).elevated()
            } else {
                Cmd::new("dpkg", &["-i", &path]).elevated()
            };
            exec::stream(out, task, &cmd).await?;
            return Ok(Installed::plain(false));
        }
        if name.ends_with(".rpm") {
            let tool = ["dnf", "zypper", "yum"].into_iter().find(|t| crate::platform::find_program(t).is_some()).unwrap_or("rpm");
            let cmd = match tool {
                "rpm" => Cmd::new("rpm", &["-U", &path]).args_if(opts.downgrade, &["--oldpackage"]),
                "zypper" => Cmd::new("zypper", &["--non-interactive", "install", &path]).args_if(opts.downgrade, &["--oldpackage"]),
                t => Cmd::new(t, &[if opts.downgrade { "downgrade" } else { "install" }, "-y", &path]),
            }
            .elevated();
            exec::stream(out, task, &cmd).await?;
            return Ok(Installed::plain(false));
        }
        if name.ends_with(".flatpak") {
            exec::stream(out, task, &Cmd::new("flatpak", &["install", "--user", "-y", "--noninteractive", &path])).await?;
            return Ok(Installed::plain(false));
        }
    }

    // Anything else (a CLI tarball, a portable zip): show the user where it is.
    reveal(out, file)?;
    Ok(Installed { path: Some(file.to_string_lossy().into()), ..Installed::plain(true) })
}

pub fn open_with_os(out: Out<'_>, file: &Path) -> Result<()> {
    use tauri_plugin_opener::OpenerExt;
    match out {
        Out::Window(app) => app.opener().open_path(file.to_string_lossy(), None::<&str>),
        Out::Terminal => tauri_plugin_opener::open_path(file, None::<&str>),
    }
    .map_err(|e| anyhow!("{e}"))
}

pub fn reveal(out: Out<'_>, file: &Path) -> Result<()> {
    use tauri_plugin_opener::OpenerExt;
    match out {
        Out::Window(app) => app.opener().reveal_item_in_dir(file),
        Out::Terminal => {
            eprintln!("Saved to {}", file.display());
            tauri_plugin_opener::reveal_item_in_dir(file)
        }
    }
    .map_err(|e| anyhow!("{e}"))
}

#[cfg(target_os = "macos")]
fn applications_dir() -> PathBuf {
    let system = PathBuf::from("/Applications");
    // Admin users can write to /Applications; everyone else gets ~/Applications.
    let probe = system.join(format!(".pakyard-{}", std::process::id()));
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(probe);
        system
    } else {
        let home = PathBuf::from(crate::platform::home_dir().unwrap_or_default()).join("Applications");
        let _ = std::fs::create_dir_all(&home);
        home
    }
}

/// Who signed an app bundle.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq)]
pub enum Signer {
    /// A Developer ID (or App Store) team, and the name it goes by.
    Team { id: String, name: String },
    /// Signed without a team (ad hoc), or not at all.
    Nobody,
    /// Signed, but changed since.
    Broken,
}

#[cfg(target_os = "macos")]
pub async fn signer(app: &Path) -> Signer {
    let p = app.to_string_lossy();
    let Ok(check) = exec::capture(&Cmd::new("/usr/bin/codesign", &["--verify", "--deep", &p])).await else { return Signer::Nobody };
    if !check.ok() {
        return if check.stderr.contains("not signed at all") { Signer::Nobody } else { Signer::Broken };
    }
    match exec::capture(&Cmd::new("/usr/bin/codesign", &["-dv", "--verbose=2", &p])).await {
        Ok(o) => read_signer(&o.stderr),
        Err(_) => Signer::Nobody,
    }
}

#[cfg(target_os = "macos")]
fn read_signer(info: &str) -> Signer {
    let field = |k: &str| info.lines().find_map(|l| l.strip_prefix(k)).map(str::trim);
    match field("TeamIdentifier=").filter(|t| !t.is_empty() && *t != "not set") {
        Some(id) => {
            // "Developer ID Application: Dynalist Inc. (6JSW4SJWN9)"
            let name = field("Authority=").map(|a| a.split_once(": ").map_or(a, |(_, n)| n)).map(|n| n.split(" (").next().unwrap_or(n)).unwrap_or(id);
            Signer::Team { id: id.into(), name: name.into() }
        }
        None => Signer::Nobody,
    }
}

/// Why `new` may not replace `old`: like Android, an update has to come from whoever signed
/// the installed copy.
#[cfg(target_os = "macos")]
fn signer_clash(name: &str, old: &Signer, new: &Signer) -> Option<String> {
    let Signer::Team { id, name: who } = old else { return None };
    let now = match new {
        Signer::Team { id: n, .. } if n == id => return None,
        Signer::Team { name, .. } => format!("is signed by {name}"),
        Signer::Nobody => "isn't signed by any developer".into(),
        Signer::Broken => "has a broken signature: it was changed after it was signed".into(),
    };
    Some(format!("Nothing was installed. The {name} you have is signed by {who}, but this download {now}. If you're sure the change is real, uninstall the copy you have first, then install this one."))
}

#[cfg(target_os = "macos")]
async fn copy_app_bundle(out: Out<'_>, task: &str, bundle: &Path, opts: &Options) -> Result<Installed> {
    let file = bundle.file_name().ok_or_else(|| anyhow!("Odd app bundle name"))?;
    let name = file.to_string_lossy().into_owned();
    // Where the installed copy is, if it's this same app; otherwise Applications.
    let dest = match &opts.at {
        Some(p) if p.file_name() == Some(file) && p.exists() => p.clone(),
        _ => applications_dir().join(file),
    };
    let staged = dest.with_file_name(format!(".{name}.pakyard-new"));
    remove(&staged);
    let label = name.trim_end_matches(".app");
    let ready = async {
        let copy = Cmd::new("ditto", &[&bundle.to_string_lossy(), &staged.to_string_lossy()]);
        let ran = exec::stream_lines(out, task, &copy, false).await?;
        if !ran.ok {
            bail!("Couldn't copy the new version: {}. The one you have is untouched.", ran.lines.last().map(String::as_str).unwrap_or("ditto failed"));
        }
        let new = signer(&staged).await;
        if dest.exists() {
            if let Some(why) = signer_clash(label, &signer(&dest).await, &new) {
                bail!(why);
            }
        }
        Ok(new)
    }
    .await;
    let new = match ready {
        Ok(n) => n,
        Err(e) => {
            remove(&staged);
            return Err(e);
        }
    };
    let first = !dest.exists();
    let accepted = exec::capture(&Cmd::new("/usr/sbin/spctl", &["--assess", "--type", "execute", &staged.to_string_lossy()])).await.is_ok_and(|o| o.ok());
    if let Signer::Team { name, .. } = &new {
        say(out, task, &format!("Signed by {name}{}.", if accepted { ", and checked by Apple" } else { "" }));
    }
    // A new app Apple hasn't checked gets macOS's own warning the first time it's opened, as it
    // would from a browser. An update to one that's already trusted here doesn't ask again.
    if first && !accepted {
        let mark = format!("0083;{:x};Pakyard;", crate::store::now());
        let _ = exec::capture(&Cmd::new("xattr", &["-w", "com.apple.quarantine", &mark, &staged.to_string_lossy()])).await;
        say(out, task, "Apple hasn't checked this app, so macOS will ask before opening it (System Settings → Privacy & Security).");
    } else {
        let _ = exec::capture(&Cmd::new("xattr", &["-dr", "com.apple.quarantine", &staged.to_string_lossy()])).await;
    }
    let keep = opts.keep.then(previous_dir);
    let previous = match swap_in(&staged, &dest, keep.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            remove(&staged);
            return Err(e);
        }
    };
    Ok(Installed { path: Some(dest.to_string_lossy().into()), previous: previous.map(|p| p.to_string_lossy().into()), ..Installed::plain(false) })
}

#[cfg(target_os = "macos")]
fn find_app(dir: &Path, depth: usize) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs = vec![];
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "app") {
            return Some(p);
        }
        if p.is_dir() && !p.is_symlink() {
            subdirs.push(p);
        }
    }
    if depth == 0 {
        return None;
    }
    subdirs.into_iter().find_map(|d| find_app(&d, depth - 1))
}

#[cfg(target_os = "macos")]
async fn mac_dmg(out: Out<'_>, task: &str, file: &Path, opts: &Options) -> Result<Installed> {
    let mount = std::env::temp_dir().join(format!("pakyard-mount-{}", crate::store::new_id()));
    tokio::fs::create_dir_all(&mount).await?;
    let attach = Cmd::new(
        "hdiutil",
        &["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", &mount.to_string_lossy(), &file.to_string_lossy()],
    );
    exec::stream(out, task, &attach).await.context("Couldn't open the disk image")?;
    let result = async {
        if let Some(bundle) = find_app(&mount, 1) {
            return copy_app_bundle(out, task, &bundle, opts).await;
        }
        let pkg = std::fs::read_dir(&mount)?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "pkg"));
        match pkg {
            Some(_) if opts.quiet => bail!("This one has an installer to click through: update it from the Updates page"),
            Some(pkg) => {
                // Copy the installer out so the image can be ejected while it runs.
                let copy = file.with_extension("pkg");
                tokio::fs::copy(&pkg, &copy).await?;
                open_with_os(out, &copy)?;
                Ok(Installed::plain(true))
            }
            None => bail!("The disk image has no app or installer in it"),
        }
    }
    .await;
    let _ = exec::capture(&Cmd::new("hdiutil", &["detach", "-quiet", "-force", &mount.to_string_lossy()])).await;
    let _ = tokio::fs::remove_dir(&mount).await;
    result
}

#[cfg(target_os = "macos")]
async fn mac_archive(out: Out<'_>, task: &str, file: &Path, opts: &Options) -> Result<Installed> {
    let dir = file.with_extension("unpacked");
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir).await?;
    let cmd = if file.to_string_lossy().ends_with(".zip") {
        Cmd::new("ditto", &["-x", "-k", &file.to_string_lossy(), &dir.to_string_lossy()])
    } else {
        Cmd::new("tar", &["-xzf", &file.to_string_lossy(), "-C", &dir.to_string_lossy()])
    };
    exec::stream(out, task, &cmd).await?;
    match find_app(&dir, 2) {
        Some(bundle) => copy_app_bundle(out, task, &bundle, opts).await,
        None if opts.quiet => bail!("There's no app in the download to install"),
        None => {
            reveal(out, &dir)?;
            Ok(Installed { path: Some(dir.to_string_lossy().into()), ..Installed::plain(true) })
        }
    }
}

#[cfg(target_os = "linux")]
async fn linux_appimage(file: &Path, display_name: &str, opts: &Options) -> Result<Installed> {
    use std::os::unix::fs::PermissionsExt;
    let home = PathBuf::from(crate::platform::home_dir().ok_or_else(|| anyhow!("No home folder"))?);
    let dir = home.join("Applications");
    tokio::fs::create_dir_all(&dir).await?;
    let slug: String = display_name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let dest = dir.join(format!("{}.AppImage", if slug.is_empty() { "app" } else { &slug }));
    let staged = dir.join(format!(".{slug}.pakyard-new"));
    let copied = async {
        tokio::fs::copy(file, &staged).await?;
        tokio::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).await
    }
    .await;
    if let Err(e) = copied {
        remove(&staged);
        return Err(anyhow!("Couldn't copy the new version: {e}. The one you have is untouched."));
    }
    let keep = opts.keep.then(previous_dir);
    let previous = swap_in(&staged, &dest, keep.as_deref())?;

    // A launcher entry so it shows up in the app menu.
    let apps = home.join(".local/share/applications");
    tokio::fs::create_dir_all(&apps).await?;
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName={display_name}\nExec=\"{}\" %U\nTerminal=false\nCategories=Utility;\nX-Pakyard=true\n",
        dest.display()
    );
    let _ = tokio::fs::write(apps.join(format!("pakyard-{}.desktop", slug.to_lowercase())), desktop).await;
    Ok(Installed { path: Some(dest.to_string_lossy().into()), previous: previous.map(|p| p.to_string_lossy().into()), ..Installed::plain(false) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(n: &str) -> Asset {
        Asset { name: n.into(), url: String::new(), size: 0, sha256: None }
    }

    #[test]
    fn finds_published_checksums() {
        let h = "a".repeat(64);
        let o = "b".repeat(64);
        assert_eq!(find_sum(&format!("{o}  other.dmg\n{h} *./dist/app.dmg\n"), "app.dmg"), Some(h.clone()));
        assert_eq!(find_sum(&format!("SHA256 (app.dmg) = {}", h.to_uppercase()), "app.dmg"), Some(h.clone()));
        assert_eq!(find_sum(&format!("{h}\n"), "app.dmg"), Some(h.clone()), "a file with only the hash");
        assert_eq!(find_sum(&format!("{o}  other.dmg"), "app.dmg"), None, "never another file's");
        let rel = ["app.dmg", "app.zip", "app.zip.sha256", "SHA256SUMS.asc", "SHA256SUMS"].map(asset);
        assert_eq!(sum_file("app.zip", &rel).unwrap().name, "app.zip.sha256");
        assert_eq!(sum_file("app.dmg", &rel).unwrap().name, "SHA256SUMS");
        assert!(sum_file("app.dmg", &["app.dmg", "app.zip", "app.zip.sha256sum"].map(asset)).is_none());
    }

    #[test]
    fn swapping_keeps_a_working_copy() {
        let d = std::env::temp_dir().join(format!("pakyard-swap-{}", crate::store::new_id()));
        let app = |n: &str, v: &str| {
            let p = d.join(n);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("v"), v).unwrap();
            p
        };
        let ver = |p: &Path| std::fs::read_to_string(p.join("v")).unwrap();
        let dest = d.join("X.app");
        let keep = d.join("previous");
        assert_eq!(swap_in(&app("new", "1"), &dest, Some(&keep)).unwrap(), None);
        let kept = swap_in(&app("new", "2"), &dest, Some(&keep)).unwrap().unwrap();
        assert_eq!((ver(&dest), ver(&kept)), ("2".into(), "1".into()));
        // The new copy going missing leaves the installed one where it was.
        assert!(swap_in(&d.join("gone"), &dest, Some(&keep)).is_err());
        assert_eq!((ver(&dest), ver(&kept)), ("2".into(), "1".into()));
        go_back(&kept, &dest).unwrap();
        assert_eq!(ver(&dest), "1");
        assert!(!kept.exists());
        assert!(go_back(&kept, &dest).is_err());
        assert_eq!(ver(&dest), "1");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "nothing left lying around");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn updates_come_from_the_same_developer() {
        let info = "Identifier=md.obsidian\nAuthority=Developer ID Application: Dynalist Inc. (6JSW4SJWN9)\nAuthority=Apple Root CA\nTeamIdentifier=6JSW4SJWN9\n";
        let a = read_signer(info);
        assert_eq!(a, Signer::Team { id: "6JSW4SJWN9".into(), name: "Dynalist Inc.".into() });
        assert_eq!(read_signer("Signature=adhoc\nTeamIdentifier=not set\n"), Signer::Nobody);
        let b = Signer::Team { id: "OTHER".into(), name: "Someone".into() };
        assert!(signer_clash("Obsidian", &a, &a).is_none());
        assert!(signer_clash("Obsidian", &a, &b).unwrap().contains("signed by Someone"));
        assert!(signer_clash("Obsidian", &a, &Signer::Nobody).is_some());
        assert!(signer_clash("Obsidian", &a, &Signer::Broken).is_some());
        assert!(signer_clash("Tool", &Signer::Nobody, &b).is_none(), "gaining a signature is fine");
    }

    /// `cargo test -- --ignored replaces_only`: real bundles, signed and re-signed.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore]
    async fn replaces_only_with_the_same_signer() {
        let d = std::env::temp_dir().join(format!("pakyard-sign-{}", crate::store::new_id()));
        std::fs::create_dir_all(d.join("dl")).unwrap();
        std::fs::create_dir_all(d.join("apps")).unwrap();
        let run = |p: &str, a: &[&str]| assert!(std::process::Command::new(p).args(a).status().unwrap().success());
        let (real, dl, at) = ("/Applications/Pakyard.app", d.join("dl/Pakyard.app"), d.join("apps/Pakyard.app"));
        run("ditto", &[real, &dl.to_string_lossy()]);
        run("ditto", &[real, &at.to_string_lossy()]);
        let opts = Options { at: Some(at.clone()), ..Default::default() };
        let r = copy_app_bundle(Out::Terminal, "t", &dl, &opts).await.unwrap();
        assert_eq!(r.path.as_deref(), Some(&*at.to_string_lossy()));
        run("codesign", &["--force", "--deep", "--sign", "-", &dl.to_string_lossy()]);
        let e = copy_app_bundle(Out::Terminal, "t", &dl, &opts).await.err().unwrap().to_string();
        println!("{e}");
        assert!(e.contains("isn't signed by any developer"), "{e}");
        assert!(matches!(signer(&at).await, Signer::Team { .. }), "the installed copy is untouched");
        assert_eq!(std::fs::read_dir(d.join("apps")).unwrap().count(), 1, "nothing left behind");
        std::fs::remove_dir_all(d).unwrap();
    }
}
