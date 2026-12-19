//! Downloading a release asset and installing it the way this OS expects.

use crate::exec::{self, Cmd, Out};
use crate::sources::Asset;
use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use serde::Serialize;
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

pub async fn download(
    out: Out<'_>,
    app_id: &str,
    http: &reqwest::Client,
    asset: &Asset,
    repo: &crate::sources::Repo,
    token: Option<&str>,
) -> Result<PathBuf> {
    let dir = match out {
        Out::Window(app) => app.path().app_cache_dir()?,
        Out::Terminal => dirs::cache_dir().ok_or_else(|| anyhow!("No cache folder"))?.join("com.iokig.pakyard"),
    }
    .join("downloads");
    tokio::fs::create_dir_all(&dir).await?;
    let safe: String = asset
        .name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || ".-_+".contains(c) { c } else { '_' })
        .collect();
    let path = dir.join(safe);

    let mut req = http.get(&asset.url).timeout(std::time::Duration::from_secs(60 * 30));
    // Tokens only go to the host that issued them (private release files).
    if let Some(t) = token.filter(|t| !t.is_empty()) {
        let host = url::Url::parse(&asset.url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
        match repo.kind {
            crate::sources::SourceKind::Github if host == "github.com" || host == "api.github.com" => req = req.bearer_auth(t),
            crate::sources::SourceKind::Gitlab if host == repo.host => req = req.header("PRIVATE-TOKEN", t),
            crate::sources::SourceKind::Forgejo if host == repo.host => req = req.header("Authorization", format!("token {t}")),
            _ => {}
        }
    }
    let resp = req.send().await.context("Couldn't start the download")?;
    if !resp.status().is_success() {
        bail!("The download failed ({})", resp.status());
    }
    let total = resp.content_length().unwrap_or(asset.size);
    let mut file = tokio::fs::File::create(&path).await?;
    let mut received = 0u64;
    let mut last = std::time::Instant::now();
    let mut body = resp.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.context("The download was interrupted")?;
        file.write_all(&chunk).await?;
        received += chunk.len() as u64;
        if last.elapsed().as_millis() > 120 {
            last = std::time::Instant::now();
            progress(out, app_id, "download", received, total);
        }
    }
    file.flush().await?;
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
}

pub async fn install(out: Out<'_>, task: &str, file: &Path, display_name: &str) -> Result<Installed> {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let _ = (task, display_name);

    #[cfg(target_os = "android")]
    {
        use tauri_plugin_apk::ApkExt;
        if !name.ends_with(".apk") {
            bail!("Only APK files install on Android");
        }
        let Out::Window(app) = out else { bail!("Installing needs the Pakyard app on Android") };
        let r = app.apk().install(&file.to_string_lossy()).map_err(|e| anyhow!("{e}"))?;
        return Ok(Installed { path: None, android_package: r.package_name, handed_off: true });
    }

    #[cfg(target_os = "macos")]
    {
        if name.ends_with(".dmg") {
            return mac_dmg(out, task, file).await;
        }
        if name.ends_with(".pkg") {
            open_with_os(out, file)?;
            return Ok(Installed { path: None, android_package: None, handed_off: true });
        }
        if name.ends_with(".zip") || name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            return mac_archive(out, task, file).await;
        }
    }

    #[cfg(windows)]
    {
        if name.ends_with(".msi") {
            exec::stream(out, task, &Cmd::new("msiexec", &["/i", &file.to_string_lossy(), "/passive", "/norestart"])).await?;
            return Ok(Installed { path: None, android_package: None, handed_off: false });
        }
        if name.ends_with(".exe") {
            // Installers bring their own UI (and UAC prompt).
            std::process::Command::new(file).spawn().context("Couldn't start the installer")?;
            return Ok(Installed { path: None, android_package: None, handed_off: true });
        }
        if name.ends_with(".msix") || name.ends_with(".msixbundle") || name.ends_with(".appx") {
            open_with_os(out, file)?;
            return Ok(Installed { path: None, android_package: None, handed_off: true });
        }
    }

    #[cfg(target_os = "linux")]
    {
        let path = file.to_string_lossy().to_string();
        if name.ends_with(".appimage") {
            return linux_appimage(file, display_name).await;
        }
        if name.ends_with(".deb") {
            let tool = if crate::platform::find_program("apt-get").is_some() { "apt-get" } else { "dpkg" };
            let cmd = if tool == "apt-get" {
                Cmd::new("apt-get", &["install", "-y", &path]).elevated()
            } else {
                Cmd::new("dpkg", &["-i", &path]).elevated()
            };
            exec::stream(out, task, &cmd).await?;
            return Ok(Installed { path: None, android_package: None, handed_off: false });
        }
        if name.ends_with(".rpm") {
            let tool = ["dnf", "zypper", "yum"].into_iter().find(|t| crate::platform::find_program(t).is_some()).unwrap_or("rpm");
            let cmd = match tool {
                "rpm" => Cmd::new("rpm", &["-U", &path]),
                "zypper" => Cmd::new("zypper", &["--non-interactive", "install", &path]),
                t => Cmd::new(t, &["install", "-y", &path]),
            }
            .elevated();
            exec::stream(out, task, &cmd).await?;
            return Ok(Installed { path: None, android_package: None, handed_off: false });
        }
        if name.ends_with(".flatpak") {
            exec::stream(out, task, &Cmd::new("flatpak", &["install", "--user", "-y", "--noninteractive", &path])).await?;
            return Ok(Installed { path: None, android_package: None, handed_off: false });
        }
    }

    // Anything else (a CLI tarball, a portable zip): show the user where it is.
    reveal(out, file)?;
    Ok(Installed { path: Some(file.to_string_lossy().into()), android_package: None, handed_off: true })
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

#[cfg(target_os = "macos")]
async fn copy_app_bundle(out: Out<'_>, task: &str, bundle: &Path) -> Result<Installed> {
    let dest_dir = applications_dir();
    let dest = dest_dir.join(bundle.file_name().ok_or_else(|| anyhow!("Odd app bundle name"))?);
    if dest.exists() {
        tokio::fs::remove_dir_all(&dest).await.with_context(|| format!("Couldn't replace {}", dest.display()))?;
    }
    exec::stream(out, task, &Cmd::new("ditto", &[&bundle.to_string_lossy(), &dest.to_string_lossy()])).await?;
    // Downloaded with Pakyard, not a browser: drop the quarantine flag Gatekeeper would
    // otherwise question, the same as installing with Homebrew.
    let _ = exec::capture(&Cmd::new("xattr", &["-dr", "com.apple.quarantine", &dest.to_string_lossy()])).await;
    Ok(Installed { path: Some(dest.to_string_lossy().into()), android_package: None, handed_off: false })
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
async fn mac_dmg(out: Out<'_>, task: &str, file: &Path) -> Result<Installed> {
    let mount = std::env::temp_dir().join(format!("pakyard-mount-{}", crate::store::new_id()));
    tokio::fs::create_dir_all(&mount).await?;
    let attach = Cmd::new(
        "hdiutil",
        &["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", &mount.to_string_lossy(), &file.to_string_lossy()],
    );
    exec::stream(out, task, &attach).await.context("Couldn't open the disk image")?;
    let result = async {
        if let Some(bundle) = find_app(&mount, 1) {
            return copy_app_bundle(out, task, &bundle).await;
        }
        let pkg = std::fs::read_dir(&mount)?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "pkg"));
        match pkg {
            Some(pkg) => {
                // Copy the installer out so the image can be ejected while it runs.
                let copy = file.with_extension("pkg");
                tokio::fs::copy(&pkg, &copy).await?;
                open_with_os(out, &copy)?;
                Ok(Installed { path: None, android_package: None, handed_off: true })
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
async fn mac_archive(out: Out<'_>, task: &str, file: &Path) -> Result<Installed> {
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
        Some(bundle) => copy_app_bundle(out, task, &bundle).await,
        None => {
            reveal(out, &dir)?;
            Ok(Installed { path: Some(dir.to_string_lossy().into()), android_package: None, handed_off: true })
        }
    }
}

#[cfg(target_os = "linux")]
async fn linux_appimage(file: &Path, display_name: &str) -> Result<Installed> {
    use std::os::unix::fs::PermissionsExt;
    let home = PathBuf::from(crate::platform::home_dir().ok_or_else(|| anyhow!("No home folder"))?);
    let dir = home.join("Applications");
    tokio::fs::create_dir_all(&dir).await?;
    let slug: String = display_name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let dest = dir.join(format!("{}.AppImage", if slug.is_empty() { "app" } else { &slug }));
    tokio::fs::copy(file, &dest).await?;
    tokio::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).await?;

    // A launcher entry so it shows up in the app menu.
    let apps = home.join(".local/share/applications");
    tokio::fs::create_dir_all(&apps).await?;
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName={display_name}\nExec=\"{}\" %U\nTerminal=false\nCategories=Utility;\nX-Pakyard=true\n",
        dest.display()
    );
    let _ = tokio::fs::write(apps.join(format!("pakyard-{}.desktop", slug.to_lowercase())), desktop).await;
    Ok(Installed { path: Some(dest.to_string_lossy().into()), android_package: None, handed_off: false })
}
