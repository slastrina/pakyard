//! Space Pakyard and the package managers can give back: old versions, download caches and
//! dependencies nothing needs any more. Scanning only looks. Cleaning runs the manager's own
//! command where it has one; the few folders Pakyard deletes itself are caches that are
//! downloaded again when they're needed.

use crate::exec::{capture, Cmd};
use crate::platform::find_program;
use anyhow::{anyhow, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: &'static str,
    /// Whose it is: a manager's id, or "pakyard".
    pub manager: &'static str,
    pub title: String,
    pub detail: String,
    /// How much it frees, when that can be known beforehand.
    pub bytes: Option<u64>,
    /// The command that does it, or None when Pakyard deletes the folder itself.
    pub command: Option<String>,
}

/// How an item is cleaned.
enum How {
    Run(Cmd),
    Delete(Vec<PathBuf>),
}

fn has(p: &str) -> bool {
    find_program(p).is_some()
}

/// The size of a folder on disk, not following links.
fn size(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if !m.is_dir() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // A hard-linked file frees nothing until its last name goes.
            return if m.nlink() > 1 { 0 } else { m.blocks() * 512 };
        }
        #[cfg(not(unix))]
        return m.len();
    }
    std::fs::read_dir(p).map(|d| d.flatten().map(|e| size(&e.path())).sum()).unwrap_or(0)
}

async fn du(paths: Vec<PathBuf>) -> u64 {
    tokio::task::spawn_blocking(move || paths.iter().map(|p| size(p)).sum()).await.unwrap_or(0)
}

async fn path_from(cmd: Cmd) -> Option<PathBuf> {
    let out = capture(&cmd).await.ok()?.stdout_or_err().ok()?;
    let p = PathBuf::from(out.lines().last()?.trim());
    p.is_absolute().then_some(p)
}

fn cargo_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(crate::platform::home_dir().unwrap_or_default()).join(".cargo"));
    ["registry/cache", "registry/src"].iter().map(|d| home.join(d)).filter(|d| d.is_dir()).collect()
}

fn how(id: &str, downloads: &Path) -> Result<How> {
    Ok(match id {
        "downloads" => How::Delete(vec![downloads.to_path_buf()]),
        "previous" => How::Delete(vec![crate::install::previous_dir()]),
        "brew-old" => How::Run(Cmd::new("brew", &["cleanup"])),
        "brew-unused" => How::Run(Cmd::new("brew", &["autoremove"])),
        "npm-cache" => How::Run(Cmd::new("npm", &["cache", "clean", "--force"])),
        "pnpm-store" => How::Run(Cmd::new("pnpm", &["store", "prune"])),
        "pip-cache" => How::Run(crate::managers::pip_global(&["cache", "purge"])?),
        "uv-cache" => How::Run(Cmd::new("uv", &["cache", "clean"])),
        "cargo-cache" => How::Delete(cargo_dirs()),
        "gem-old" => How::Run(Cmd::new("gem", &["cleanup"])),
        "apt-unused" => How::Run(Cmd::new("apt-get", &["autoremove", "-y"]).elevated()),
        "apt-cache" => How::Run(Cmd::new("apt-get", &["clean"]).elevated()),
        "dnf-unused" => How::Run(Cmd::new("dnf", &["autoremove", "-y"]).elevated()),
        "dnf-cache" => How::Run(Cmd::new("dnf", &["clean", "packages"]).elevated()),
        "zypper-cache" => How::Run(Cmd::new("zypper", &["clean"]).elevated()),
        "pacman-cache" => How::Run(Cmd::new("pacman", &["-Sc", "--noconfirm"]).elevated()),
        "flatpak-unused" => How::Run(Cmd::new("flatpak", &["uninstall", "--unused", "-y", "--noninteractive"])),
        "scoop-old" => How::Run(Cmd::new("scoop", &["cleanup", "*"])),
        "scoop-cache" => How::Run(Cmd::new("scoop", &["cache", "rm", "*"])),
        _ => return Err(anyhow!("Unknown clean-up {id}")),
    })
}

/// Everything worth cleaning, biggest first.
pub async fn scan(downloads: &Path) -> Vec<Item> {
    let item = |id: &'static str, manager: &'static str, title: &str, detail: String, bytes: Option<u64>| {
        let command = match how(id, downloads) {
            Ok(How::Run(c)) => Some(c.display()),
            _ => None,
        };
        Item { id, manager, title: title.into(), detail, bytes, command }
    };
    let cache = "Downloaded again when something needs it.";
    // Below this it isn't worth a row.
    const MIN: u64 = 1_000_000;
    let ours = async {
        let mut v = vec![];
        let d = du(vec![downloads.to_path_buf()]).await;
        if d > MIN {
            v.push(item("downloads", "pakyard", "Installers Pakyard downloaded", "Files left from installing apps from releases.".into(), Some(d)));
        }
        let prev = crate::install::previous_dir();
        let names: Vec<String> = std::fs::read_dir(&prev).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().trim_end_matches(".previous").trim_end_matches(".app").to_string()).collect();
        if !names.is_empty() {
            v.push(item("previous", "pakyard", "Earlier copies of updated apps", format!("{}. Without them, those apps can't go back in one click.", names.join(", ")), Some(du(vec![prev]).await)));
        }
        v
    };
    let brew = async {
        if !has("brew") {
            return vec![];
        }
        let (a, b) = (Cmd::new("brew", &["cleanup", "--dry-run"]), Cmd::new("brew", &["autoremove", "--dry-run"]));
        let (a, b) = tokio::join!(capture(&a), capture(&b));
        let mut v = vec![];
        if let Some(n) = a.ok().and_then(|o| brew_frees(&o.stdout)) {
            v.push(item("brew-old", "brew", "Old versions and downloads", "Versions Homebrew has already replaced, and what it downloaded to install them.".into(), Some(n)));
        }
        let unused = b.map(|o| brew_unused(&o.stdout)).unwrap_or_default();
        if !unused.is_empty() {
            v.push(item("brew-unused", "brew", "Dependencies nothing uses", unused.join(", "), None));
        }
        v
    };
    let js = async {
        let mut v = vec![];
        if has("npm") {
            if let Some(p) = path_from(Cmd::new("npm", &["config", "get", "cache"])).await {
                let n = du(vec![p.join("_cacache"), p.join("_npx")]).await;
                if n > MIN {
                    v.push(item("npm-cache", "npm", "Download cache", cache.into(), Some(du(vec![p.join("_cacache")]).await)));
                }
            }
        }
        if has("pnpm") {
            v.push(item("pnpm-store", "pnpm", "Packages no project uses", "pnpm works out which ones when it runs.".into(), None));
        }
        v
    };
    let py = async {
        let mut v = vec![];
        if let Ok(c) = crate::managers::pip_global(&["cache", "dir"]) {
            if let Some(p) = path_from(c).await {
                let n = du(vec![p]).await;
                if n > MIN {
                    v.push(item("pip-cache", "pip", "Download cache", cache.into(), Some(n)));
                }
            }
        }
        if has("uv") {
            if let Some(p) = path_from(Cmd::new("uv", &["cache", "dir"])).await {
                let n = du(vec![p]).await;
                if n > MIN {
                    v.push(item("uv-cache", "uv", "Download cache", cache.into(), Some(n)));
                }
            }
        }
        v
    };
    let rest = async {
        let mut v = vec![];
        let c = cargo_dirs();
        if !c.is_empty() {
            let n = du(c).await;
            if n > MIN {
                v.push(item("cargo-cache", "cargo", "Downloaded crates", "Cargo downloads them again for the next build that needs them.".into(), Some(n)));
            }
        }
        // macOS's own gems aren't ours to clean.
        if find_program("gem").is_some_and(|p| !p.starts_with("/usr/bin") && !p.starts_with("/System")) {
            let old = capture(&Cmd::new("gem", &["cleanup", "--dryrun"])).await.map(|o| gem_old(&o.stdout)).unwrap_or_default();
            if !old.is_empty() {
                v.push(item("gem-old", "gem", "Old gem versions", old.join(", "), None));
            }
        }
        if has("scoop") {
            v.push(item("scoop-old", "scoop", "Old versions", "Versions Scoop has already replaced.".into(), None));
            v.push(item("scoop-cache", "scoop", "Download cache", cache.into(), None));
        }
        v
    };
    let linux = async {
        let mut v = vec![];
        if !cfg!(target_os = "linux") {
            return v;
        }
        for (prog, id, dir) in [("apt-get", "apt-cache", "/var/cache/apt/archives"), ("dnf", "dnf-cache", "/var/cache/libdnf5"), ("zypper", "zypper-cache", "/var/cache/zypp/packages"), ("pacman", "pacman-cache", "/var/cache/pacman/pkg")] {
            if has(prog) {
                let n = du(vec![dir.into()]).await;
                if n > MIN {
                    v.push(item(id, if prog == "apt-get" { "apt" } else { prog }, "Downloaded packages", cache.into(), Some(n)));
                }
            }
        }
        if has("apt-get") {
            let l = capture(&Cmd::new("apt-get", &["-s", "autoremove"])).await.map(|o| apt_unused(&o.stdout)).unwrap_or_default();
            if !l.is_empty() {
                v.push(item("apt-unused", "apt", "Dependencies nothing uses", l.join(", "), None));
            }
        }
        if has("dnf") {
            v.push(item("dnf-unused", "dnf", "Dependencies nothing uses", "DNF works out which ones when it runs.".into(), None));
        }
        if has("flatpak") {
            v.push(item("flatpak-unused", "flatpak", "Runtimes no app uses", "Flatpak works out which ones when it runs.".into(), None));
        }
        v
    };
    let (a, b, c, d, e, f) = tokio::join!(ours, brew, js, py, rest, linux);
    let mut all: Vec<Item> = [a, b, c, d, e, f].into_iter().flatten().collect();
    all.sort_by_key(|i| std::cmp::Reverse(i.bytes.unwrap_or(0)));
    all
}

/// Cleans one thing. `run` runs a command (streaming it to the window or the terminal).
pub async fn clean<F, Fut>(id: &str, downloads: &Path, run: F) -> Result<()>
where
    F: FnOnce(Cmd) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    match how(id, downloads)? {
        How::Run(c) => run(c).await,
        How::Delete(dirs) => {
            for d in dirs {
                // What's in it, not the folder itself: something may be about to write there.
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    let r = if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
                    r.map_err(|e| anyhow!("Couldn't delete {}: {e}", p.display()))?;
                }
            }
            Ok(())
        }
    }
}

/// "==> This operation would free approximately 4.8GB of disk space."
fn brew_frees(text: &str) -> Option<u64> {
    let t = text.split("free approximately ").nth(1)?.split_whitespace().next()?;
    let at = t.find(|c: char| c.is_ascii_alphabetic())?;
    let n: f64 = t[..at].replace(',', "").parse().ok()?;
    let unit = match &t[at..] {
        "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => 1.0,
    };
    Some((n * unit) as u64).filter(|n| *n > 0)
}

/// The names under "==> Would autoremove 2 unneeded formulae:".
fn brew_unused(text: &str) -> Vec<String> {
    text.lines().skip_while(|l| !l.contains("autoremove")).skip(1).take_while(|l| !l.starts_with("==>")).map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
}

fn gem_old(text: &str) -> Vec<String> {
    text.lines().filter_map(|l| l.split("Would uninstall ").nth(1)).map(|s| s.trim().to_string()).collect()
}

/// "Remv libfoo1 [1.2] …" from a simulated autoremove.
fn apt_unused(text: &str) -> Vec<String> {
    text.lines().filter_map(|l| l.strip_prefix("Remv ")?.split_whitespace().next().map(String::from)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dry_runs() {
        assert_eq!(brew_frees("Would remove: x\n==> This operation would free approximately 4.8GB of disk space."), Some(4_800_000_000));
        assert_eq!(brew_frees(""), None);
        assert_eq!(brew_unused("==> Would autoremove 1 unneeded formula:\nicu4c@78\n"), ["icu4c@78"]);
        assert!(brew_unused("").is_empty());
        assert_eq!(gem_old("Cleaning up installed gems...\nDry Run Mode: Would uninstall minitest-5.11.3\nClean up complete"), ["minitest-5.11.3"]);
        assert_eq!(apt_unused("Reading…\nRemv libfoo1 [1.2] [bar]\n"), ["libfoo1"]);
    }

    #[tokio::test]
    async fn empties_a_folder_it_owns() {
        let d = std::env::temp_dir().join(format!("pakyard-clean-{}", crate::store::new_id()));
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/b/f"), vec![1u8; 9000]).unwrap();
        assert!(size(&d) >= 9000);
        clean("downloads", &d, |_| async { panic!("no command for this one") }).await.unwrap();
        assert!(d.is_dir() && std::fs::read_dir(&d).unwrap().next().is_none());
        assert!(clean("nope", &d, |_| async { Ok(()) }).await.is_err());
        std::fs::remove_dir_all(d).unwrap();
    }
}
