//! Moving to another computer: one file with the apps from releases, every package manager's
//! packages and sources, shortcuts and settings, and what's still missing when it's opened
//! somewhere else. It's an ordinary Pakyard export with more in it, so Import reads it too.

use crate::managers::{self, sources::Source, Package, Scope};
use crate::store::{Data, Settings};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Entry {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// An export without tokens or anything that only makes sense on this device.
pub fn export(data: &Data) -> serde_json::Value {
    let mut data = data.clone();
    data.settings.github_token = None;
    data.settings.gitlab_token = None;
    data.settings.host_tokens.clear();
    data.settings.rattleboard.key = None;
    for a in &mut data.apps {
        a.latest = None;
        a.ahead = None;
        a.previous = None;
    }
    serde_json::json!({ "pakyard": 1, "apps": data.apps, "workspaces": data.workspaces, "settings": data.settings })
}

fn usable() -> Vec<&'static dyn managers::Manager> {
    managers::for_this_os().into_iter().filter(|m| m.meta().global && !m.meta().system && crate::platform::find_program(m.meta().program).is_some()).collect()
}

/// The whole computer: `export` plus packages, their sources, and shortcuts.
pub async fn capture(data: &Data) -> serde_json::Value {
    let all = Scope::default();
    let lists = join_all(usable().into_iter().map(|m| {
        let all = &all;
        async move {
            let id = m.meta().id;
            (id, m.chosen(all).await.unwrap_or_default(), managers::sources::list(id, all).await.unwrap_or_default())
        }
    }))
    .await;
    let mut packages = BTreeMap::new();
    let mut from = BTreeMap::new();
    for (id, list, sources) in lists {
        let list: Vec<Entry> = list.into_iter().map(|p| Entry { name: Some(p.name).filter(|n| *n != p.id), id: p.id, kind: p.kind }).collect();
        if !list.is_empty() {
            packages.insert(id, list);
        }
        if !sources.is_empty() && portable_sources(id) {
            from.insert(id, sources);
        }
    }
    let mut out = export(data);
    out["os"] = serde_json::json!(crate::platform::current().os);
    out["packages"] = serde_json::json!(packages);
    out["packageSources"] = serde_json::json!(from);
    #[cfg(desktop)]
    {
        out["shortcuts"] = serde_json::json!(crate::shortcuts::load());
    }
    out
}

/// Sources that can be added by name and link on another computer. Links can carry a
/// password (a private npm registry or pip index), so those stay behind.
fn portable_sources(id: &str) -> bool {
    matches!(id, "brew" | "flatpak" | "scoop")
}

/// What one package manager would do here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    pub manager: String,
    pub name: String,
    /// The manager is on this computer.
    pub available: bool,
    /// It can't be: this is another system.
    pub other_system: bool,
    pub missing: Vec<Package>,
    pub have: usize,
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Apps from releases that aren't tracked here yet, by name.
    pub apps: Vec<String>,
    pub parts: Vec<Part>,
    pub shortcuts: Vec<String>,
    pub settings: bool,
}

/// Compares a file from `capture` with this computer. Changes nothing.
pub async fn plan(text: &str, data: &Data) -> anyhow::Result<Plan> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|_| anyhow::anyhow!("That isn't a file Pakyard saved"))?;
    if v.get("pakyard").is_none() {
        anyhow::bail!("That isn't a file Pakyard saved. To track apps from another list, use Import");
    }
    let apps = crate::import::parse(text)
        .apps
        .into_iter()
        .filter_map(|a| {
            let repo = crate::sources::parse(&a.url).ok()?;
            (!data.apps.iter().any(|x| x.repo == repo)).then(|| a.name.unwrap_or_else(|| repo.name().into()))
        })
        .collect();
    let packages: BTreeMap<String, Vec<Entry>> = v.get("packages").and_then(|p| serde_json::from_value(p.clone()).ok()).unwrap_or_default();
    let mut from: BTreeMap<String, Vec<Source>> = v.get("packageSources").and_then(|p| serde_json::from_value(p.clone()).ok()).unwrap_or_default();
    let here = crate::platform::current().os;
    let parts = join_all(packages.into_iter().filter_map(|(id, want)| {
        let m = managers::get(&id)?;
        let wanted = from.remove(&id).unwrap_or_default();
        Some(async move {
            let meta = m.meta();
            let other_system = !meta.platforms.contains(&here);
            let available = !other_system && crate::platform::find_program(meta.program).is_some();
            let all = Scope::default();
            let (have, known) = if available { (m.list(&all).await.unwrap_or_default(), managers::sources::list(&id, &all).await.unwrap_or_default()) } else { (vec![], vec![]) };
            let (got, missing) = split(want, &have);
            Part {
                name: meta.name.into(),
                available,
                other_system,
                have: got,
                missing,
                sources: wanted.into_iter().filter(|s| !known.iter().any(|k| k.name.eq_ignore_ascii_case(&s.name))).collect(),
                manager: id,
            }
        })
    }))
    .await;
    #[cfg(desktop)]
    let shortcuts = shortcuts_in(&v).into_iter().filter(|s| !crate::shortcuts::load().iter().any(|h| h.name == s.name)).map(|s| s.name).collect();
    #[cfg(not(desktop))]
    let shortcuts = vec![];
    Ok(Plan { apps, parts, shortcuts, settings: v.get("settings").is_some_and(|s| s.is_object()) })
}

fn split(want: Vec<Entry>, have: &[Package]) -> (usize, Vec<Package>) {
    let n = want.len();
    let missing: Vec<Package> = want
        .into_iter()
        .filter(|w| !have.iter().any(|h| managers::verify::same_name(&h.id, &w.id) && (w.kind.is_none() || h.kind.is_none() || (w.kind.as_deref() == Some("cask")) == (h.kind.as_deref() == Some("cask")))))
        .map(|w| Package { name: w.name.unwrap_or_else(|| w.id.clone()), kind: w.kind, ..Package::new(w.id, None) })
        .collect();
    (n - missing.len(), missing)
}

#[cfg(desktop)]
pub fn shortcuts_in(v: &serde_json::Value) -> Vec<crate::shortcuts::Shortcut> {
    v.get("shortcuts").and_then(|s| serde_json::from_value(s.clone()).ok()).unwrap_or_default()
}

/// The file's apps as not installed here yet: the versions in it are the other computer's.
pub fn apps_only(text: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(text) else { return text.into() };
    for a in v["apps"].as_array_mut().into_iter().flatten() {
        for k in ["installedVersion", "installedPath", "lastError"] {
            a[k] = serde_json::Value::Null;
        }
    }
    v.to_string()
}

/// A file or folder on some computer, whichever system it came from ("/Users/…", "C:\\…").
fn is_local(s: &str) -> bool {
    s.starts_with(['/', '\\', '~']) || (s.as_bytes().get(1) == Some(&b':') && s.as_bytes()[0].is_ascii_alphabetic())
}

/// The other computer's preferences over these, keeping what belongs to this one: tokens,
/// picked program copies, and paths.
pub fn merge_settings(mine: &Settings, theirs: &serde_json::Value) -> Settings {
    let Ok(t) = serde_json::from_value::<Settings>(theirs.clone()) else { return mine.clone() };
    let mut held = mine.held.clone();
    held.extend(t.held.iter().filter(|h| h.dir.is_none() && !mine.held.contains(h)).cloned());
    let mut launcher = mine.launcher.clone();
    launcher.extend(t.launcher.iter().filter(|l| !mine.launcher.iter().any(|m| m.key == l.key)).cloned());
    let mut catalogs = mine.catalogs.clone();
    catalogs.extend(t.catalogs.iter().filter(|c| !mine.catalogs.contains(c) && !is_local(c)).cloned());
    Settings {
        github_token: mine.github_token.clone(),
        gitlab_token: mine.gitlab_token.clone(),
        host_tokens: mine.host_tokens.clone(),
        program_paths: mine.program_paths.clone(),
        rattleboard: mine.rattleboard.clone(),
        notify_to: mine.notify_to.clone(),
        update_last_check: mine.update_last_check,
        update_latest: mine.update_latest.clone(),
        update_url: mine.update_url.clone(),
        update_ahead: mine.update_ahead.clone(),
        welcome: mine.welcome,
        held,
        launcher,
        catalogs,
        ..t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whats_missing() {
        let e = |id: &str, k: Option<&str>| Entry { id: id.into(), name: None, kind: k.map(Into::into) };
        let have = [Package { kind: Some("formula".into()), ..Package::new("docker", Some("1".into())) }, Package { kind: Some("dependency".into()), ..Package::new("jq", Some("1".into())) }];
        let (n, missing) = split(vec![e("docker", Some("cask")), e("jq", Some("formula")), e("bat", None)], &have);
        assert_eq!(n, 1, "jq is here, if only as a dependency");
        assert_eq!(missing.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["docker", "bat"], "the docker formula isn't the docker app");
    }

    #[test]
    fn keeps_what_belongs_to_this_computer() {
        let mine = Settings { github_token: Some("mine".into()), theme: "dark".into(), welcome: 3, ..Default::default() };
        let s = merge_settings(&mine, &serde_json::json!({ "theme": "light", "githubToken": "theirs", "catalogs": ["me/list", "/Users/them/list", "C:\\lists", "~/lists", "https://x.dev/l.json"], "welcome": 1 }));
        assert_eq!((s.theme.as_str(), s.github_token.as_deref(), s.welcome), ("light", Some("mine"), 3));
        assert_eq!(s.catalogs, ["me/list", "https://x.dev/l.json"]);
        let a = apps_only(r#"{"pakyard":1,"apps":[{"name":"x","installedVersion":"1","installedPath":"/A"}]}"#);
        assert!(!a.contains("\"1\"") && !a.contains("/A"));
    }
}
