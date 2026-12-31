//! Finding an installed app by name and opening it, for Discover's Open buttons, the
//! launcher, the tray menu and `pls run`: app bundles on macOS, Start menu shortcuts on
//! Windows, .desktop entries (Flatpak and Snap included) on Linux.

use std::path::{Path, PathBuf};

/// Lower-case letters and digits only, so "OBS Studio", "obs-studio" and "OBS" compare.
pub fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// How well a found name fits what's wanted: exact beats one being the start of the other.
fn score(found: &str, wanted: &[String]) -> Option<u8> {
    let f = norm(found);
    if f.len() < 3 {
        return None;
    }
    let mut best = None;
    for w in wanted {
        if w.len() < 3 {
            continue;
        }
        let s = if &f == w {
            3
        } else if w.starts_with(&f) || f.starts_with(w.as_str()) {
            // "OBS" for "OBS Studio", "Docker" for "Docker Desktop". The shorter one has to be
            // a fair share of the longer, so "Zed" doesn't find "Zed Preview Helper Tool".
            let (a, b) = (f.len().min(w.len()), f.len().max(w.len()));
            if a * 3 >= b {
                2
            } else {
                continue;
            }
        } else {
            continue;
        };
        best = best.max(Some(s));
    }
    best
}

fn home() -> PathBuf {
    PathBuf::from(crate::platform::home_dir().unwrap_or_default())
}

/// Candidates: (display name, path to open).
fn candidates() -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    if cfg!(target_os = "macos") {
        let dirs = [PathBuf::from("/Applications"), PathBuf::from("/Applications/Utilities"), home().join("Applications"), PathBuf::from("/System/Applications")];
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "app") {
                    out.push((p.file_stem().unwrap_or_default().to_string_lossy().into_owned(), p));
                } else if p.is_dir() {
                    // Apps that come in a folder: /Applications/DaVinci Resolve/DaVinci Resolve.app
                    if let Ok(inner) = std::fs::read_dir(&p) {
                        for e in inner.flatten().map(|e| e.path()).filter(|q| q.extension().is_some_and(|x| x == "app")) {
                            out.push((e.file_stem().unwrap_or_default().to_string_lossy().into_owned(), e));
                        }
                    }
                }
            }
        }
    } else if cfg!(windows) {
        let mut roots = vec![];
        for var in ["ProgramData", "APPDATA"] {
            if let Some(v) = std::env::var_os(var) {
                roots.push(PathBuf::from(v).join(r"Microsoft\Windows\Start Menu\Programs"));
            }
        }
        for r in roots {
            walk(&r, 3, &mut |p| {
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                    let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    // Not the uninstallers and help files that sit beside the app.
                    let l = stem.to_lowercase();
                    if !l.contains("uninstall") && !l.contains("readme") && !l.contains("help") {
                        out.push((stem, p.to_path_buf()));
                    }
                }
            });
        }
    } else if cfg!(target_os = "linux") {
        let dirs = [
            PathBuf::from("/usr/share/applications"),
            PathBuf::from("/usr/local/share/applications"),
            home().join(".local/share/applications"),
            PathBuf::from("/var/lib/flatpak/exports/share/applications"),
            home().join(".local/share/flatpak/exports/share/applications"),
            PathBuf::from("/var/lib/snapd/desktop/applications"),
        ];
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for p in rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "desktop")) {
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                if text.lines().any(|l| l.trim() == "NoDisplay=true") {
                    continue;
                }
                let name = text.lines().find_map(|l| l.strip_prefix("Name=")).unwrap_or_default().to_string();
                let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                out.push((name, p.clone()));
                out.push((stem, p));
            }
        }
    }
    out
}

fn walk(dir: &Path, depth: u8, f: &mut dyn FnMut(&Path)) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                walk(&p, depth - 1, f);
            }
        } else {
            f(&p);
        }
    }
}

/// Is the app at `path` named exactly one of `names` ("OBS Studio.app" for "OBS Studio")?
/// Finding an app to open can go by a near name; anything that would remove one can't:
/// "android" must not mean Android Studio.
pub fn named_exactly(path: &Path, names: &[&str]) -> bool {
    let stem = norm(&path.file_stem().unwrap_or_default().to_string_lossy());
    stem.len() >= 3 && names.iter().any(|n| norm(n) == stem)
}

/// Where an app with one of these names is installed, if anywhere.
pub fn locate(names: &[&str]) -> Option<PathBuf> {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return None;
    }
    let wanted: Vec<String> = names.iter().map(|n| norm(n)).filter(|n| !n.is_empty()).collect();
    let mut best: Option<(u8, usize, PathBuf)> = None;
    for (name, path) in candidates() {
        if let Some(s) = score(&name, &wanted) {
            // Prefer the better fit, then the shorter name (the app over its helpers).
            let len = name.len();
            if best.as_ref().is_none_or(|(bs, bl, _)| s > *bs || (s == *bs && len < *bl)) {
                best = Some((s, len, path));
            }
        }
    }
    best.map(|(_, _, p)| p)
}

/// Locates many apps in one pass over the disk: key → path.
pub fn locate_all(apps: &[(String, Vec<String>)]) -> std::collections::HashMap<String, String> {
    let found = candidates();
    let mut out = std::collections::HashMap::new();
    for (key, names) in apps {
        let wanted: Vec<String> = names.iter().map(|n| norm(n)).filter(|n| !n.is_empty()).collect();
        let mut best: Option<(u8, usize, &PathBuf)> = None;
        for (name, path) in &found {
            if let Some(s) = score(name, &wanted) {
                if best.as_ref().is_none_or(|(bs, bl, _)| s > *bs || (s == *bs && name.len() < *bl)) {
                    best = Some((s, name.len(), path));
                }
            }
        }
        if let Some((_, _, p)) = best {
            out.insert(key.clone(), p.to_string_lossy().into_owned());
        }
    }
    out
}

/// Opens an app (bundle, shortcut, .desktop entry, AppImage or program) without waiting.
pub fn open(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("{} isn't there any more", path.display()));
    }
    let mut c = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("/usr/bin/open");
        c.arg(path);
        c
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]).arg(path);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        c
    } else if path.extension().is_some_and(|x| x == "desktop") {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if crate::platform::find_program("gtk-launch").is_some() {
            let mut c = std::process::Command::new("gtk-launch");
            c.arg(stem);
            c
        } else {
            let mut c = std::process::Command::new("gio");
            c.arg("launch").arg(path);
            c
        }
    } else {
        std::process::Command::new(path)
    };
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    c.spawn().map(|_| ()).map_err(|e| format!("Couldn't open {}: {e}", path.display()))
}

/// Runs a launcher command: in a terminal window (left open, so its output stays), or quietly
/// in the background through the user's shell.
pub fn run_command(line: &str, dir: Option<&str>, terminal: bool, title: &str) -> Result<(), String> {
    let dir = dir.filter(|d| !d.trim().is_empty()).map(|d| match d.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None => PathBuf::from(d),
    });
    if let Some(d) = &dir {
        if !d.is_dir() {
            return Err(format!("{} isn't a folder", d.display()));
        }
    }
    let spawn = |mut c: std::process::Command| -> Result<(), String> {
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        c.env("PATH", crate::platform::search_path());
        c.spawn().map(|_| ()).map_err(|e| format!("Couldn't run {title}: {e}"))
    };
    if !terminal {
        let mut c = if cfg!(windows) {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", line]);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                c.creation_flags(0x0800_0000);
            }
            c
        } else {
            let sh = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
            let mut c = std::process::Command::new(sh);
            c.args(["-lc", line]);
            c
        };
        if let Some(d) = &dir {
            c.current_dir(d);
        }
        return spawn(c);
    }
    let cd = dir.as_ref().map(|d| d.to_string_lossy().into_owned());
    if cfg!(target_os = "macos") {
        // A .command file opens in the user's own terminal app, with no permission prompt.
        let file = std::env::temp_dir().join(format!("pakyard-{}.command", norm(title).chars().take(32).collect::<String>()));
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        let mut script = String::from("#!/bin/zsh -l\n");
        if let Some(d) = &cd {
            script.push_str(&format!("cd {}\n", q(d)));
        }
        script.push_str(line);
        script.push('\n');
        std::fs::write(&file, script).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755));
        }
        let mut c = std::process::Command::new("/usr/bin/open");
        c.arg(&file);
        return spawn(c);
    }
    if cfg!(windows) {
        let full = match &cd {
            Some(d) => format!("cd /d \"{d}\" && {line}"),
            None => line.to_string(),
        };
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", title, "cmd", "/K", &full]);
        return spawn(c);
    }
    // Linux: the first terminal that's installed; the shell stays open afterwards.
    let keep = format!("{line}; exec \"${{SHELL:-sh}}\"");
    for (term, flag) in [("x-terminal-emulator", "-e"), ("gnome-terminal", "--"), ("konsole", "-e"), ("xfce4-terminal", "-x"), ("kitty", "--"), ("alacritty", "-e"), ("wezterm", "start --"), ("foot", "--"), ("xterm", "-e")] {
        if crate::platform::find_program(term).is_some() {
            let mut c = std::process::Command::new(term);
            c.args(flag.split(' ')).args(["sh", "-c", &keep]);
            if let Some(d) = &dir {
                c.current_dir(d);
            }
            return spawn(c);
        }
    }
    Err("No terminal app found: turn off \"Open in a terminal\" to run it in the background".into())
}

/// osascript's arguments for having Finder move something to the Trash. Finder may, where
/// even root may not, and asks for the password itself when the app isn't the person's own.
#[cfg(target_os = "macos")]
pub fn finder_trash(p: &str) -> [&str; 11] {
    [
        "-e", "on run argv",
        "-e", "with timeout of 600 seconds",
        "-e", "tell application \"Finder\" to delete (POSIX file (item 1 of argv) as alias)",
        "-e", "end timeout",
        "-e", "end run",
        p,
    ]
}

/// Moves something Pakyard installed to the Trash (macOS, Linux; deleted when there's no
/// trash). Windows apps are removed through their own uninstaller instead.
pub fn trash(p: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let ok = std::process::Command::new("/usr/bin/osascript").args(finder_trash(p)).output().map_err(|e| e.to_string())?;
        if !ok.status.success() {
            let e = String::from_utf8_lossy(&ok.stderr).trim().to_string();
            return Err(crate::permissions::refused(&e).map(String::from).unwrap_or(e));
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        if crate::platform::find_program("gio").is_some() && std::process::Command::new("gio").args(["trash", p]).status().is_ok_and(|s| s.success()) {
        } else {
            std::fs::remove_file(p).map_err(|e| e.to_string())?;
        }
        // The launcher entry Pakyard made for an AppImage.
        if let Some(home) = crate::platform::home_dir() {
            let stem = std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            let _ = std::fs::remove_file(PathBuf::from(home).join(format!(".local/share/applications/pakyard-{stem}.desktop")));
        }
        return Ok(());
    }
    #[allow(unreachable_code)]
    {
        let _ = p;
        Err("remove it from Settings → Apps".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_needs_the_exact_name() {
        let studio = Path::new("/Users/x/Applications/Android Studio.app");
        assert!(!named_exactly(studio, &["android"]));
        assert!(!named_exactly(studio, &["retroshelf"]));
        assert!(named_exactly(studio, &["Android Studio"]));
        assert!(named_exactly(Path::new("/Applications/OBS Studio.app"), &["obs-studio"]));
        // Opening can still go by a near name.
        assert_eq!(score("Android Studio", &[norm("android")]), Some(2));
    }

    #[test]
    fn names_match_sensibly() {
        let w = |s: &[&str]| s.iter().map(|x| norm(x)).collect::<Vec<_>>();
        assert_eq!(score("OBS", &w(&["OBS Studio", "obs"])), Some(3));
        assert_eq!(score("Visual Studio Code", &w(&["Visual Studio Code"])), Some(3));
        assert_eq!(score("Docker", &w(&["Docker Desktop"])), Some(2));
        assert_eq!(score("Zed Preview Helper Tool", &w(&["Zed"])), None);
        assert_eq!(score("Notes", &w(&["Obsidian"])), None);
        assert_eq!(score("ab", &w(&["ab"])), None);
    }
}
