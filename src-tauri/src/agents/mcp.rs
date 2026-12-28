//! Pakyard as an MCP server, so agent apps (Claude Code, Cursor, Codex, …) can see what's out
//! of date, track new apps and run package-manager updates as tool calls.
//!
//! `pakyard --mcp` speaks JSON-RPC 2.0 over stdio, one message per line, with MCP's
//! lifecycle and tools methods (`initialize`, `notifications/initialized`, `ping`,
//! `tools/list`, `tools/call`). It runs without the window: it reads Pakyard's saved list,
//! runs the package managers itself, and leaves apps it's asked to track in an inbox the
//! window picks up (so the two never overwrite each other's saves).

use crate::managers::{self, Package, Scope};
use crate::sources;
use crate::store::Data;
use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;

pub const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Pakyard's data folder, as Tauri names it (app_data_dir), for use without the window.
pub fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_default().join("com.iokig.pakyard")
}

pub(crate) fn load() -> Data {
    let mut data: Data = std::fs::read_to_string(data_dir().join("pakyard.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    // What `pls` just did, before the window has picked it up.
    let waiting: Vec<InboxApp> = std::fs::read_to_string(inbox_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    for it in &waiting {
        if it.apply_hold(&mut data) || it.installed_version.is_none() {
            continue;
        }
        if let Some(a) = sources::parse(&it.url).ok().and_then(|r| data.apps.iter_mut().find(|a| a.repo == r)) {
            a.installed_version = it.installed_version.clone();
            a.options.skip_version = it.skip_version.clone();
            a.previous = it.previous.clone();
        }
    }
    data
}

impl InboxApp {
    /// Makes a hold (or lets one go); false when this item is about something else.
    pub fn apply_hold(&self, data: &mut Data) -> bool {
        if let Some(h) = &self.held {
            data.settings.held.retain(|x| !(x.manager == h.manager && x.id == h.id && x.dir == h.dir));
            if !self.remove {
                data.settings.held.push(h.clone());
            }
            return true;
        }
        let Some(on) = self.hold else { return false };
        if let Some(a) = sources::parse(&self.url).ok().and_then(|r| data.apps.iter_mut().find(|a| a.repo == r)) {
            a.options.hold = on;
            if !on {
                a.options.skip_version = None;
            }
        }
        true
    }
}

pub fn inbox_path() -> PathBuf {
    data_dir().join("inbox.json")
}

/// A change to the app list from an agent or `pls`, waiting for the window to make it: track
/// a new app, record a version `pls` installed, or stop tracking one.
#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct InboxApp {
    pub url: String,
    pub name: Option<String>,
    pub installed_version: Option<String>,
    #[serde(default)]
    pub track_only: bool,
    #[serde(default)]
    pub installed_path: Option<String>,
    #[serde(default)]
    pub remove: bool,
    /// The copy the install replaced, kept to go back to.
    #[serde(default)]
    pub previous: Option<crate::store::Previous>,
    /// A version not to offer (it was just gone back from).
    #[serde(default)]
    pub skip_version: Option<String>,
    /// Hold a tracked app at its version (or let it go again).
    #[serde(default)]
    pub hold: Option<bool>,
    /// Hold a package, or with `remove` let it go: `url` is empty then.
    #[serde(default)]
    pub held: Option<crate::store::Held>,
}

pub(crate) fn push_inbox(item: InboxApp) -> Result<(), String> {
    let path = inbox_path();
    let mut list: Vec<InboxApp> = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    list.push(item);
    std::fs::create_dir_all(data_dir()).map_err(|e| e.to_string())?;
    std::fs::write(&path, serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

pub fn tools() -> Value {
    let scope = json!({ "type": "string", "description": "A project folder (absolute path) for project-level managers like npm, pnpm, pip (virtualenv), Poetry or uv. Leave out for system-wide." });
    let manager = json!({ "type": "string", "description": "Package manager id from list_package_managers, for example brew, winget, apt, npm, pip, softwareupdate" });
    json!([
        {
            "name": "list_updates",
            "description": "Everything with an update waiting: tracked apps with a newer release, and outdated packages from every package manager and the system's own updates (macOS Software Update, Windows Update, …). Start here when the user asks what needs updating.",
            "inputSchema": { "type": "object", "properties": {
                "refresh_apps": { "type": "boolean", "description": "Ask the release sites again instead of using the last check (slower)." },
                "managers": { "type": "array", "items": { "type": "string" }, "description": "Only these package managers (ids). Default: all that are installed." }
            } }
        },
        {
            "name": "list_apps",
            "description": "The apps Pakyard tracks from GitHub, GitLab and Codeberg releases, with the installed and newest versions.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "check_releases",
            "description": "Look up a repository's newest release and the download Pakyard would pick for this computer, without tracking it.",
            "inputSchema": { "type": "object", "properties": { "url": { "type": "string", "description": "github.com/owner/app, owner/app, gitlab.com/group/app or codeberg.org/owner/app" }, "prereleases": { "type": "boolean" } }, "required": ["url"] }
        },
        {
            "name": "track_app",
            "description": "Start tracking an app's releases in Pakyard. It appears in the Pakyard window, where the user installs or updates it. track_only: notify about new versions but never install.",
            "inputSchema": { "type": "object", "properties": {
                "url": { "type": "string" },
                "name": { "type": "string" },
                "installed_version": { "type": "string", "description": "The version the user already has, if any" },
                "track_only": { "type": "boolean" }
            }, "required": ["url"] }
        },
        {
            "name": "list_package_managers",
            "description": "The package managers and system updaters Pakyard can use on this computer, with their ids and whether each is installed.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "search_packages",
            "description": "Search a package manager's catalogue (PyPI-based managers only find exact names).",
            "inputSchema": { "type": "object", "properties": { "manager": manager, "query": { "type": "string" }, "dir": scope }, "required": ["manager", "query"] }
        },
        {
            "name": "install_package",
            "description": "Install a package with a package manager. Changes the user's system: only when the user asked for it.",
            "inputSchema": { "type": "object", "properties": { "manager": manager, "package": { "type": "string", "description": "The package id as the manager knows it (a brew token, a winget Id, an npm name, …)" }, "kind": { "type": "string", "description": "Homebrew only: \"cask\" for apps" }, "dir": scope }, "required": ["manager", "package"] }
        },
        {
            "name": "update_packages",
            "description": "Update one package, or everything a package manager has outdated when package is left out. Changes the user's system: only when the user asked for it. System updates (softwareupdate, windowsupdate) may ask for an administrator password and can need a restart.",
            "inputSchema": { "type": "object", "properties": { "manager": manager, "package": { "type": "string" }, "kind": { "type": "string" }, "dir": scope }, "required": ["manager"] }
        }
    ])
}

fn arg<'a>(a: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    a.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty())
}

fn scope(a: &Map<String, Value>) -> Scope {
    Scope { dir: arg(a, "dir").map(PathBuf::from) }
}

pub(crate) fn tokens(d: &Data) -> sources::Tokens {
    sources::Tokens {
        github: d.settings.github_token.clone().filter(|t| !t.is_empty()).or_else(crate::gh_cli_token),
        gitlab: d.settings.gitlab_token.clone(),
        hosts: d.settings.host_tokens.clone(),
    }
}

fn pkg_json(p: &Package) -> Value {
    json!({ "id": p.id, "name": p.name, "installed": p.version, "latest": p.latest, "kind": p.kind, "about": p.description, "security": p.security })
}

fn manager(id: &str) -> Result<&'static dyn managers::Manager, String> {
    let m = managers::get(id).ok_or_else(|| format!("No package manager called {id}; see list_package_managers"))?;
    if !m.meta().platforms.contains(&crate::platform::current().os) || crate::platform::find_program(m.meta().program).is_none() {
        return Err(format!("{} isn't installed on this computer", m.meta().name));
    }
    Ok(m)
}

async fn call_tool(name: &str, a: &Map<String, Value>) -> Result<Value, String> {
    let http = sources::client();
    match name {
        "list_updates" => {
            let mut data = load();
            if a.get("refresh_apps").and_then(|v| v.as_bool()).unwrap_or(false) {
                let t = tokens(&data);
                for app in &mut data.apps {
                    if let Ok(rel) = sources::releases(&http, &app.repo, &t).await {
                        (app.latest, app.ahead) = crate::offered(crate::platform::current(), &rel, &app.options);
                    }
                }
            }
            let apps: Vec<Value> = data
                .apps
                .iter()
                .filter(|x| x.held().is_none() && matches!((&x.latest, &x.installed_version), (Some(l), Some(i)) if crate::version::is_newer(&l.version, i)))
                .map(|x| json!({ "name": x.name, "repo": x.repo.web_url(), "installed": x.installed_version, "latest": x.latest.as_ref().map(|l| &l.version), "newer_without_download": x.ahead, "track_only": x.options.track_only }))
                .collect();
            let only: Option<Vec<String>> = a.get("managers").and_then(|v| serde_json::from_value(v.clone()).ok());
            let mut packages = Map::new();
            for m in managers::for_this_os() {
                let meta = m.meta();
                if !meta.global || data.settings.hidden_managers.iter().any(|h| h == meta.id) {
                    continue;
                }
                if only.as_ref().is_some_and(|o| !o.iter().any(|x| x == meta.id)) || crate::platform::find_program(meta.program).is_none() {
                    continue;
                }
                let mut found = m.outdated(&Scope::default()).await;
                if let (true, Ok(l)) = (data.settings.security_check, &mut found) {
                    crate::security::annotate(&http, meta.id, l).await;
                }
                match found.map(|l| data.settings.split_held(meta.id, None, l).0) {
                    Ok(list) if !list.is_empty() => {
                        packages.insert(meta.id.into(), json!({ "name": meta.name, "system": meta.system, "outdated": list.iter().map(pkg_json).collect::<Vec<_>>() }));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        packages.insert(meta.id.into(), json!({ "name": meta.name, "error": e.to_string() }));
                    }
                }
            }
            for w in &data.workspaces {
                for id in &w.managers {
                    let Ok(m) = manager(id) else { continue };
                    let dir = PathBuf::from(&w.dir);
                    if let Ok(list) = m.outdated(&Scope { dir: Some(dir.clone()) }).await {
                        let list = data.settings.split_held(id, Some(&dir), list).0;
                        if !list.is_empty() {
                            packages.insert(format!("{id}@{}", w.dir), json!({ "name": format!("{} · {}", w.name, m.meta().name), "dir": w.dir, "outdated": list.iter().map(pkg_json).collect::<Vec<_>>() }));
                        }
                    }
                }
            }
            Ok(json!({ "apps": apps, "packages": packages }))
        }
        "list_apps" => {
            let data = load();
            Ok(json!(data.apps.iter().map(|x| json!({
                "name": x.name, "repo": x.repo.web_url(), "installed": x.installed_version,
                "latest": x.latest.as_ref().map(|l| &l.version), "newer_without_download": x.ahead, "track_only": x.options.track_only,
                "last_error": x.last_error,
            })).collect::<Vec<_>>()))
        }
        "check_releases" => {
            let url = arg(a, "url").ok_or("url is required")?;
            let repo = sources::parse(url).map_err(|e| e.to_string())?;
            let rel = sources::releases(&http, &repo, &tokens(&load())).await.map_err(|e| e.to_string())?;
            let o = crate::store::AppOptions { prereleases: a.get("prereleases").and_then(|v| v.as_bool()).unwrap_or(false), ..Default::default() };
            let (latest, ahead) = crate::offered(crate::platform::current(), &rel, &o);
            let pick = latest.as_ref().and_then(|r| crate::assets::rank(crate::platform::current(), &r.assets, None).into_iter().next()).map(|(x, _)| x.name);
            Ok(json!({
                "repo": repo.web_url(),
                "latest": latest.as_ref().map(|l| json!({ "version": l.version, "title": l.title, "published": l.published_at, "url": l.html_url })),
                "newer_without_download": ahead,
                "download_for_this_computer": pick,
                "releases": rel.len(),
            }))
        }
        "track_app" => {
            let url = arg(a, "url").ok_or("url is required")?;
            let repo = sources::parse(url).map_err(|e| e.to_string())?;
            if load().apps.iter().any(|x| x.repo == repo) {
                return Ok(json!({ "result": format!("{} is already tracked", repo.path) }));
            }
            push_inbox(InboxApp {
                url: repo.web_url(),
                name: arg(a, "name").map(String::from),
                installed_version: arg(a, "installed_version").map(String::from),
                track_only: a.get("track_only").and_then(|v| v.as_bool()).unwrap_or(false),
                ..Default::default()
            })?;
            Ok(json!({ "result": format!("Added {} to Pakyard. It shows up in the Pakyard window within a few minutes (or straight away if it's open and you click Check now).", repo.path) }))
        }
        "list_package_managers" => {
            let os = crate::platform::current().os;
            Ok(json!(managers::all().iter().filter(|m| m.meta().platforms.contains(&os)).map(|m| {
                let meta = m.meta();
                json!({ "id": meta.id, "name": meta.name, "installed": crate::platform::find_program(meta.program).is_some(), "system": meta.system, "project_level": meta.project, "searchable": meta.search })
            }).collect::<Vec<_>>()))
        }
        "search_packages" => {
            let m = manager(arg(a, "manager").ok_or("manager is required")?)?;
            let q = arg(a, "query").ok_or("query is required")?;
            let list = m.search(&scope(a), q).await.map_err(|e| e.to_string())?;
            Ok(json!(list.iter().take(40).map(pkg_json).collect::<Vec<_>>()))
        }
        "install_package" | "update_packages" => {
            if cfg!(feature = "store") {
                return Err("This edition of Pakyard doesn't run package managers".into());
            }
            let m = manager(arg(a, "manager").ok_or("manager is required")?)?;
            let s = scope(a);
            let pkg = arg(a, "package").map(|id| Package { kind: arg(a, "kind").map(String::from), ..Package::new(id, None) });
            let all = name == "update_packages" && pkg.is_none();
            let mut before = if all { m.outdated(&s).await.ok() } else { None };
            if let (true, Some(l)) = (load().settings.security_check, &mut before) {
                crate::security::annotate(&http, m.meta().id, l).await;
            }
            // Packages the user holds stay put, so the rest go one at a time.
            let (go, held) = load().settings.split_held(m.meta().id, s.dir.as_deref(), before.clone().unwrap_or_default());
            if !held.is_empty() {
                let mut done = vec![];
                for p in &go {
                    let cmd = m.upgrade(&s, Some(p)).map_err(|e| e.to_string())?;
                    let ok = crate::exec::capture(&cmd).await.is_ok_and(|o| o.ok());
                    crate::history::record(crate::history::packages(m.meta().id, s.dir.as_deref(), "update", "agent", std::slice::from_ref(p), ok, None));
                    done.push(json!({ "package": p.id, "ok": ok }));
                }
                return Ok(json!({ "updated": done, "held_by_user": held.iter().map(|p| &p.id).collect::<Vec<_>>() }));
            }
            let cmd = if name == "install_package" {
                m.install(&s, pkg.as_ref().ok_or("package is required")?)
            } else {
                m.upgrade(&s, pkg.as_ref())
            }
            .map_err(|e| e.to_string())?;
            let out = crate::exec::capture(&cmd).await.map_err(|e| e.to_string())?;
            if let Some(b) = &before {
                crate::record_all(m, &s, b, "agent", None).await;
            } else {
                let verb = if name == "install_package" { "install" } else { "update" };
                crate::history::record(crate::history::packages(m.meta().id, s.dir.as_deref(), verb, "agent", pkg.as_slice(), out.ok(), None));
            }
            let tail = |t: &str| t.lines().rev().take(25).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            Ok(json!({ "command": cmd.display(), "ok": out.ok(), "output": tail(&out.stdout), "errors": tail(&out.stderr) }))
        }
        _ => Err(format!("Unknown tool {name}")),
    }
}

/// Answer one JSON-RPC message; None for notifications.
pub async fn handle(msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let id = id?; // notifications get no answer
    let result: Result<Value, (i64, String)> = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("");
            let v = if PROTOCOL_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSIONS[0] };
            Ok(json!({
                "protocolVersion": v,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "pakyard", "title": "Pakyard", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Pakyard keeps the user's apps and packages up to date. Use list_updates to see what's waiting; only install or update when the user asks."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            Ok(match call_tool(name, &args).await {
                Ok(v) => json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }] }),
                Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
            })
        }
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    })
}

/// `pakyard --mcp`: serve on stdio until the agent closes it.
pub fn serve() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let answers: Vec<Value> = batch.iter().filter_map(|m| rt.block_on(handle(m))).collect();
                (!answers.is_empty()).then(|| Value::Array(answers))
            }
            Ok(msg) => rt.block_on(handle(&msg)),
            Err(_) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } })),
        };
        if let Some(r) = reply {
            let _ = writeln!(out, "{r}");
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_and_tools() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let init = rt.block_on(handle(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}))).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(rt.block_on(handle(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))).is_none());
        let list = rt.block_on(handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"list_updates") && names.contains(&"track_app") && names.contains(&"update_packages"));
        let bad = rt.block_on(handle(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nope"}}))).unwrap();
        assert_eq!(bad["result"]["isError"], true);
    }
}
