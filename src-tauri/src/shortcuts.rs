//! Shortcuts for `pls run <name>`: a name bound to an app, a script or file, or a shell
//! command. Kept in their own file (shortcuts.json in Pakyard's data folder) so the window
//! and `pls` can both change them without overwriting each other's saves.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Shortcut {
    pub name: String,
    /// What runs: an app bundle or program, a script or file, or a command line.
    pub target: String,
    /// "app" | "file" | "command"
    pub kind: String,
    /// The folder it runs in; the current folder when empty.
    #[serde(default)]
    pub dir: Option<String>,
}

fn path() -> PathBuf {
    crate::agents::mcp::data_dir().join("shortcuts.json")
}

pub fn load() -> Vec<Shortcut> {
    std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(list: &[Shortcut]) -> Result<()> {
    let p = path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(list)?)?;
    std::fs::rename(tmp, p)?;
    Ok(())
}

pub fn valid_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 40 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
        bail!("Shortcut names are letters, numbers, - _ and . (like deploy or notes)");
    }
    Ok(())
}

fn expand(s: &str) -> PathBuf {
    match s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        Some(rest) => PathBuf::from(crate::platform::home_dir().unwrap_or_default()).join(rest),
        None => PathBuf::from(s),
    }
}

/// Works out what `target` is: an existing app or file becomes an absolute path, anything
/// else is a command line.
pub fn classify(target: &str, cwd: &Path) -> (String, &'static str) {
    let t = target.trim();
    let p = expand(t);
    let p = if p.is_relative() { cwd.join(p) } else { p };
    if !t.contains(' ') || p.exists() {
        if let Ok(abs) = p.canonicalize() {
            let is_app = abs.extension().is_some_and(|x| x == "app") && abs.is_dir();
            let s = abs.to_string_lossy().trim_start_matches(r"\\?\").to_string();
            return (s, if is_app { "app" } else { "file" });
        }
    }
    (t.to_string(), "command")
}

/// Adds or replaces a shortcut.
pub fn bind(name: &str, target: &str, dir: Option<String>, cwd: &Path) -> Result<Shortcut> {
    valid_name(name)?;
    if target.trim().is_empty() {
        bail!("Say what {name} should run: an app, a script, or a command");
    }
    let (target, kind) = classify(target, cwd);
    let sc = Shortcut { name: name.to_string(), target, kind: kind.into(), dir: dir.filter(|d| !d.is_empty()) };
    let mut list = load();
    list.retain(|s| !s.name.eq_ignore_ascii_case(name));
    list.push(sc.clone());
    list.sort_by_key(|s| s.name.to_lowercase());
    save(&list)?;
    Ok(sc)
}

pub fn unbind(name: &str) -> Result<()> {
    let mut list = load();
    let before = list.len();
    list.retain(|s| !s.name.eq_ignore_ascii_case(name));
    if list.len() == before {
        return Err(anyhow!("There's no shortcut called {name}"));
    }
    save(&list)
}

pub fn find(name: &str) -> Option<Shortcut> {
    load().into_iter().find(|s| s.name.eq_ignore_ascii_case(name))
}

/// The process a shortcut starts, with `args` passed on to it.
pub fn command(sc: &Shortcut, args: &[String]) -> std::process::Command {
    let mut c = match sc.kind.as_str() {
        "app" => open_app(&sc.target, args),
        "file" => run_file(Path::new(&sc.target), args),
        _ => shell(&sc.target, args),
    };
    if let Some(d) = &sc.dir {
        c.current_dir(expand(d));
    }
    c
}

#[cfg(target_os = "macos")]
fn open_app(target: &str, args: &[String]) -> std::process::Command {
    let mut c = std::process::Command::new("/usr/bin/open");
    c.arg("-a").arg(target);
    if !args.is_empty() {
        c.arg("--args").args(args);
    }
    c
}

#[cfg(not(target_os = "macos"))]
fn open_app(target: &str, args: &[String]) -> std::process::Command {
    run_file(Path::new(target), args)
}

fn run_file(p: &Path, args: &[String]) -> std::process::Command {
    let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if cfg!(windows) {
        let mut c = match ext.as_str() {
            "ps1" => {
                let mut c = std::process::Command::new("powershell");
                c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(p);
                c
            }
            "exe" | "com" => std::process::Command::new(p),
            "bat" | "cmd" => {
                let mut c = std::process::Command::new("cmd");
                c.arg("/C").arg(p);
                c
            }
            _ => {
                // Documents, folders, shortcuts: whatever Windows opens them with.
                let mut c = std::process::Command::new("cmd");
                c.args(["/C", "start", ""]).arg(p);
                c
            }
        };
        c.args(args);
        return c;
    }
    if p.is_dir() || !is_executable(p) {
        // A folder or a document: open it the way the desktop would.
        let mut c = std::process::Command::new(if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" });
        c.arg(p);
        return c;
    }
    let mut c = std::process::Command::new(p);
    c.args(args);
    c
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata().map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(_: &Path) -> bool {
    true
}

/// A command line runs in the user's own shell, so their aliases' PATH and quoting apply;
/// extra arguments arrive as "$@".
fn shell(line: &str, args: &[String]) -> std::process::Command {
    if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg(line).args(args);
        return c;
    }
    let sh = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
    let mut c = std::process::Command::new(sh);
    c.arg("-lc").arg(format!("{line} \"$@\"")).arg("pls").args(args);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("deploy").is_ok());
        assert!(valid_name("my-app_2.0").is_ok());
        assert!(valid_name("").is_err());
        assert!(valid_name("rm -rf").is_err());
    }

    #[test]
    fn classifies_targets() {
        let tmp = std::env::temp_dir();
        let (t, k) = classify("echo hello world", &tmp);
        assert_eq!((t.as_str(), k), ("echo hello world", "command"));
        let (_, k) = classify(".", &tmp);
        assert_eq!(k, "file");
        let (t, k) = classify("npm", &tmp);
        assert_eq!((t.as_str(), k), ("npm", "command"));
    }
}
