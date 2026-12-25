//! What Pakyard changed on this device, newest last: one JSON object per line in
//! history.jsonl, so the window, `pls` and agents can all add to it without overwriting
//! each other. It never leaves the device and isn't part of an export.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

/// Trimmed back to KEEP once it grows past MAX lines.
const MAX: usize = 2000;
const KEEP: usize = 1000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Entry {
    pub at: u64,
    /// "app" for apps from releases, otherwise the package manager's id.
    pub source: String,
    /// The app's id in Pakyard, or the package's id.
    pub id: String,
    pub name: String,
    pub kind: Option<String>,
    pub dir: Option<String>,
    /// "install", "update", "back" (to an older version) or "uninstall".
    pub action: String,
    pub from: Option<String>,
    pub to: Option<String>,
    pub ok: bool,
    /// What went wrong, or worth knowing.
    pub note: Option<String>,
    /// "window", "pls", "agent" or "auto".
    pub by: String,
}

static DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

fn file() -> PathBuf {
    DIR.get().cloned().unwrap_or_else(|| dirs::data_dir().unwrap_or_default().join("com.iokig.pakyard")).join("history.jsonl")
}

pub fn record(entries: Vec<Entry>) {
    append(&file(), entries);
}

fn append(path: &std::path::Path, entries: Vec<Entry>) {
    let mut text = String::new();
    for mut e in entries {
        if e.at == 0 {
            e.at = crate::store::now();
        }
        e.note = e.note.map(|n| n.chars().take(400).collect());
        if let Ok(line) = serde_json::to_string(&e) {
            text.push_str(&line);
            text.push('\n');
        }
    }
    if text.is_empty() {
        return;
    }
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // One write in append mode, so two programs' lines don't mix.
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(text.as_bytes());
    }
}

/// Newest first.
pub fn list() -> Vec<Entry> {
    read(&file())
}

fn read(path: &std::path::Path) -> Vec<Entry> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > MAX {
        let kept = lines[lines.len() - KEEP..].join("\n") + "\n";
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, kept).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
    lines.iter().rev().take(KEEP).filter_map(|l| serde_json::from_str(l).ok()).collect()
}

pub fn clear() -> std::io::Result<()> {
    match std::fs::remove_file(file()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Entries for changes to packages.
pub fn packages(m: &str, dir: Option<&std::path::Path>, action: &str, by: &str, list: &[crate::managers::Package], ok: bool, note: Option<String>) -> Vec<Entry> {
    list.iter()
        .map(|p| Entry {
            source: m.into(),
            id: p.id.clone(),
            name: if p.name.is_empty() { p.id.clone() } else { p.name.clone() },
            kind: p.kind.clone(),
            dir: dir.map(|d| d.to_string_lossy().into_owned()),
            action: action.into(),
            from: p.version.clone(),
            to: if action == "uninstall" { None } else { p.latest.clone() },
            ok,
            note: note.clone(),
            by: by.into(),
            at: 0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_reads_back_and_trims() {
        let dir = std::env::temp_dir().join(format!("pakyard-history-{}", crate::store::new_id()));
        let f = dir.join("history.jsonl");
        append(&f, vec![Entry { name: "one".into(), at: 1, ..Default::default() }]);
        append(&f, vec![Entry { name: "two".into(), ..Default::default() }]);
        let l = read(&f);
        assert_eq!(l.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["two", "one"]);
        assert!(l[0].at > 1, "stamped with the time");
        append(&f, (0..MAX).map(|i| Entry { name: i.to_string(), at: 5, ..Default::default() }).collect());
        assert_eq!(read(&f).len(), KEEP);
        assert_eq!(std::fs::read_to_string(&f).unwrap().lines().count(), KEEP);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
