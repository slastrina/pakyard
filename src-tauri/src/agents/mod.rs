//! Agents: AI agent apps (Claude Code, Cursor, Codex, Gemini CLI, …) use Pakyard through its
//! MCP server (`mcp`, run as `pakyard --mcp`) and a skill that says when to. Settings →
//! Agents finds which agent apps are installed and connects each one by editing its config
//! (`harness`, with `jsonc` for comment-preserving edits), the same way Rattleboard does:
//! preview first, back up what it edits, and take out exactly what it put in.

// Shared with Rattleboard; Pakyard doesn't use the alert hooks.
#[allow(dead_code)]
pub mod harness;
#[allow(dead_code)]
pub mod jsonc;
pub mod mcp;

use harness::{Change, Env, Launch, State, Want};
use serde::Serialize;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

fn launch() -> Launch {
    let exe = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok().or(Some(p))).unwrap_or_default();
    let mut exe = exe.to_string_lossy().to_string();
    // canonicalize() on Windows gives a \\?\ path, which some apps can't start.
    if let Some(s) = exe.strip_prefix(r"\\?\") {
        exe = s.to_string();
    }
    Launch { exe, profile: None, target: None }
}

/// At launch: skills installed by an earlier version get this version's text. Release builds
/// only, so a debug build never touches the user's agent apps.
pub fn refresh_skills() {
    if cfg!(debug_assertions) {
        return;
    }
    for f in harness::refresh_skills(&harness::all(&Env::system(), &launch())) {
        eprintln!("Pakyard: updated the skill at {}", f.display());
    }
}

fn state_path(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().app_config_dir().ok()?.join("agents.json"))
}

fn load_state(app: &AppHandle) -> State {
    state_path(app).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_state(app: &AppHandle, st: &State) {
    if let Some(p) = state_path(app) {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = serde_json::to_string_pretty(st) {
            let _ = std::fs::write(p, s);
        }
    }
}

/// Where this copy would be started from, if that's somewhere it won't stay.
fn exe_warning(exe: &str) -> Option<&'static str> {
    if exe.contains("/AppTranslocation/") || exe.starts_with("/Volumes/") {
        Some("Pakyard is running from the disk image or Downloads. Move it to Applications and open it from there first, so agent apps can find it later.")
    } else if cfg!(debug_assertions) {
        Some("This is a development build: agent apps would start this copy, which moves when it's rebuilt.")
    } else {
        None
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessView {
    id: &'static str,
    name: &'static str,
    installed: bool,
    connected: bool,
    skill: bool,
    config: String,
    note: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentsView {
    harnesses: Vec<HarnessView>,
    exe: String,
    warning: Option<&'static str>,
}

#[tauri::command]
pub fn agents_list() -> AgentsView {
    let l = launch();
    let hs = harness::all(&Env::system(), &l);
    let harnesses = hs
        .iter()
        .map(|h| {
            let (connected, _) = harness::status(h);
            HarnessView {
                id: h.id,
                name: h.name,
                installed: h.installed(),
                connected,
                skill: h.has(harness::Part::Skill),
                config: h.mcp_file.to_string_lossy().to_string(),
                note: h.note,
            }
        })
        .collect();
    AgentsView { harnesses, warning: exe_warning(&l.exe), exe: l.exe }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePreview {
    path: String,
    /// "create" | "edit" | "delete"
    action: &'static str,
    diff: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    files: Vec<FilePreview>,
    /// Ties Confirm to exactly these files' contents
    token: String,
}

fn fingerprint(changes: &[Change]) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for c in changes {
        (&c.path, &c.before, &c.after).hash(&mut h);
    }
    format!("{:016x}", h.finish())
}

fn plan_for(app: &AppHandle, id: &str, connect: bool) -> Result<Vec<Change>, String> {
    let hs = harness::all(&Env::system(), &launch());
    let h = hs.iter().find(|h| h.id == id).ok_or("Unknown agent app")?;
    // MCP and the skill; never the board-style alert hooks.
    harness::plan(h, Want { mcp: connect, alerts: false }, &load_state(app))
}

/// What connecting or disconnecting would change, file by file.
#[tauri::command]
pub fn agents_preview(app: AppHandle, id: String, connect: bool) -> Result<Preview, String> {
    let changes = plan_for(&app, &id, connect)?;
    let files = changes
        .iter()
        .map(|c| FilePreview {
            path: c.path.to_string_lossy().to_string(),
            action: match (&c.before, &c.after) {
                (None, _) => "create",
                (_, None) => "delete",
                _ => "edit",
            },
            diff: harness::diff(c.before.as_deref().unwrap_or(""), c.after.as_deref().unwrap_or("")),
        })
        .collect();
    Ok(Preview { token: fingerprint(&changes), files })
}

fn backup(path: &std::path::Path) -> Result<(), String> {
    let stamp = crate::store::now();
    let name = format!("{}.pakyard-backup-{stamp}", path.file_name().unwrap_or_default().to_string_lossy());
    std::fs::copy(path, path.with_file_name(name)).map(|_| ()).map_err(|e| format!("Couldn't back up {}: {e}", path.display()))
}

/// Makes the changes the preview showed, after backing up each file it edits. If any file
/// changed since the preview, nothing is written and the preview has to be looked at again.
#[tauri::command]
pub fn agents_apply(app: AppHandle, id: String, connect: bool, token: String) -> Result<AgentsView, String> {
    let changes = plan_for(&app, &id, connect)?;
    if fingerprint(&changes) != token {
        return Err("A file changed since the preview. Look it over again, then confirm.".into());
    }
    for c in &changes {
        if c.before.is_some() && !c.own {
            backup(&c.path)?;
        }
    }
    let mut st = load_state(&app);
    for c in &changes {
        let key = c.path.to_string_lossy().to_string();
        match &c.after {
            Some(text) => {
                if let Some(d) = c.path.parent() {
                    std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
                }
                std::fs::write(&c.path, text).map_err(|e| format!("Couldn't write {}: {e}", c.path.display()))?;
            }
            None => {
                let _ = std::fs::remove_file(&c.path);
                if let Some(d) = c.path.parent().filter(|d| d.file_name().is_some_and(|n| n == "pakyard")) {
                    let _ = std::fs::remove_dir(d);
                }
            }
        }
        if c.state == harness::FileState::default() {
            st.remove(&key);
        } else {
            st.insert(key, c.state.clone());
        }
    }
    save_state(&app, &st);
    Ok(agents_list())
}
