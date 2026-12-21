//! Where Pakyard is running, and the shell PATH it should use when it runs package managers.
//!
//! Apps launched from the Dock, Start menu or a desktop launcher don't inherit the PATH a
//! terminal sets up (Homebrew, nvm, pyenv, cargo, …). On macOS and Linux Pakyard asks the
//! user's login shell for its PATH once at startup and adds the usual install locations.

use serde::Serialize;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Macos,
    Windows,
    Linux,
    Android,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Arch {
    X86_64,
    Aarch64,
    Arm,
    X86,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
}

pub fn current() -> Platform {
    let os = if cfg!(target_os = "android") {
        Os::Android
    } else if cfg!(target_os = "macos") {
        Os::Macos
    } else if cfg!(windows) {
        Os::Windows
    } else {
        Os::Linux
    };
    let arch = if cfg!(target_arch = "aarch64") {
        Arch::Aarch64
    } else if cfg!(target_arch = "arm") {
        Arch::Arm
    } else if cfg!(target_arch = "x86") {
        Arch::X86
    } else {
        Arch::X86_64
    };
    Platform { os, arch }
}

static SEARCH_PATH: OnceLock<String> = OnceLock::new();

/// The PATH used to find and run package managers.
pub fn search_path() -> &'static str {
    SEARCH_PATH.get_or_init(build_search_path)
}

fn build_search_path() -> String {
    let sep = if cfg!(windows) { ";" } else { ":" };
    let mut parts: Vec<String> = Vec::new();
    let mut push = |p: String| {
        if !p.is_empty() && !parts.contains(&p) {
            parts.push(p);
        }
    };

    #[cfg(all(unix, not(target_os = "android")))]
    if let Some(shell_path) = login_shell_path() {
        for p in shell_path.split(':') {
            push(p.to_string());
        }
    }
    if let Ok(p) = std::env::var("PATH") {
        for p in p.split(sep) {
            push(p.to_string());
        }
    }

    let home = home_dir().unwrap_or_default();
    #[cfg(unix)]
    for p in [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/home/linuxbrew/.linuxbrew/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
        "/snap/bin",
        "/var/lib/flatpak/exports/bin",
    ] {
        push(p.to_string());
    }
    if !home.is_empty() {
        #[cfg(unix)]
        for p in [".cargo/bin", ".local/bin", ".npm-global/bin", ".bun/bin", "Library/pnpm", ".local/share/pnpm"] {
            push(format!("{home}/{p}"));
        }
        #[cfg(windows)]
        for p in [r"scoop\shims", r".cargo\bin", r"AppData\Roaming\npm", r"AppData\Local\pnpm", r"AppData\Local\Microsoft\WindowsApps"] {
            push(format!(r"{home}\{p}"));
        }
    }
    #[cfg(windows)]
    {
        if let Ok(pd) = std::env::var("ProgramData") {
            push(format!(r"{pd}\chocolatey\bin"));
        }
        if let Ok(pf) = std::env::var("ProgramFiles") {
            push(format!(r"{pf}\nodejs"));
        }
    }
    parts.join(sep)
}

pub fn home_dir() -> Option<String> {
    #[cfg(windows)]
    {
        std::env::var("USERPROFILE").ok()
    }
    #[cfg(not(windows))]
    {
        std::env::var("HOME").ok()
    }
}

#[cfg(all(unix, not(target_os = "android")))]
fn login_shell_path() -> Option<String> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c", "printf '__PAKYARD__%s__PAKYARD__' \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // A slow or broken shell profile must not hold up startup.
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let start = text.find("__PAKYARD__")? + "__PAKYARD__".len();
    let end = text[start..].find("__PAKYARD__")? + start;
    Some(text[start..end].to_string())
}

/// Copies of programs picked in Pakyard over the first on PATH, by program name. Loaded from
/// the settings file on first use (so `pls` gets them too) and replaced whenever it's saved.
static PROGRAM_PATHS: std::sync::RwLock<Option<std::collections::BTreeMap<String, String>>> = std::sync::RwLock::new(None);

pub fn set_program_paths(map: &std::collections::BTreeMap<String, String>) {
    if let Ok(mut g) = PROGRAM_PATHS.write() {
        *g = Some(map.clone());
    }
}

pub fn picked(name: &str) -> Option<std::path::PathBuf> {
    if PROGRAM_PATHS.read().ok()?.is_none() {
        #[cfg(desktop)]
        {
            let data = crate::agents::mcp::load();
            set_program_paths(&data.settings.program_paths);
        }
        #[cfg(not(desktop))]
        set_program_paths(&Default::default());
    }
    let p = std::path::PathBuf::from(PROGRAM_PATHS.read().ok()?.as_ref()?.get(name)?);
    p.is_file().then_some(p)
}

/// Resolve a program name: the copy picked in Pakyard, else the first on the search PATH.
pub fn find_program(name: &str) -> Option<std::path::PathBuf> {
    if let Some(p) = picked(name) {
        return Some(p);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
    which::which_in(name, Some(search_path()), cwd).ok()
}

/// Every copy of a program on the search PATH, the one Pakyard runs first (picked, or first on PATH). Links to the
/// same file count once.
pub fn find_all_programs(name: &str) -> Vec<std::path::PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
    let mut seen = std::collections::HashSet::new();
    let found = which::which_in_all(name, Some(search_path()), cwd).map(|it| it.collect::<Vec<_>>()).unwrap_or_default();
    picked(name).into_iter().chain(found).filter(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))).collect()
}
