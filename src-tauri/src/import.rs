//! Reading an app list to import: a Pakyard export, another Android updater's export (app
//! entries with a `url` and settings of their own), any JSON list of `url`s, or plain text
//! with one link per line. Importing over what's already here merges, never replaces.

use crate::store::{AppOptions, TrackedApp, Workspace};
use serde_json::Value;

/// One app from the file, before it's matched against what's tracked.
#[derive(Debug, Default)]
pub struct Incoming {
    pub url: String,
    pub name: Option<String>,
    pub installed: Option<String>,
    pub options: AppOptions,
    /// The file says it isn't a repository (a download page, a store): not something
    /// Pakyard can track.
    pub not_repo: bool,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub apps: Vec<Incoming>,
    pub workspaces: Vec<Workspace>,
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Some exports keep an app's settings as a JSON string inside the JSON.
fn object(v: Option<&Value>) -> Value {
    match v {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
        Some(o @ Value::Object(_)) => o.clone(),
        _ => Value::Null,
    }
}

/// An entry from another updater's export: its `id` is the Android package name, and its
/// settings say whether to take pre-releases and which file to pick.
fn foreign(item: &Value, url: String) -> Incoming {
    let extra = object(item.get("additionalSettings"));
    let package = text(item, "id").filter(|id| id.contains('.') && !id.contains('/') && !id.contains(' '));
    // Which kind of source the entry is: a git host Pakyard reads, or a web page, a store, a
    // mirror it doesn't. With no say, only the hosts that are plainly git hosts count, since
    // any other link would otherwise pass for a self-hosted Forgejo.
    let host = url.split("://").nth(1).unwrap_or(&url).split('/').next().unwrap_or("").to_ascii_lowercase();
    let not_repo = match text(item, "overrideSource").map(|s| s.to_ascii_lowercase()) {
        Some(src) => !["github", "gitlab", "codeberg", "forgejo", "gitea", "fdroid", "izzyondroid"].contains(&src.as_str()),
        None => !(host.ends_with("github.com") || host.contains("gitlab") || host == "codeberg.org" || crate::sources::parse(&url).is_ok_and(|r| r.kind == crate::sources::SourceKind::Fdroid)),
    };
    // A filter that picks files by leaving matches out can't be carried over as one that
    // picks them.
    let inverted = extra.get("invertAPKFilter").and_then(|b| b.as_bool()).unwrap_or(false);
    Incoming {
        url,
        name: text(&extra, "appName").or_else(|| text(item, "name")),
        installed: text(item, "installedVersion"),
        options: AppOptions {
            prereleases: extra.get("includePrereleases").and_then(|b| b.as_bool()).unwrap_or(false),
            asset_filter: text(&extra, "apkFilterRegEx").filter(|_| !inverted),
            android_package: package,
            track_only: extra.get("trackOnly").and_then(|b| b.as_bool()).unwrap_or(false),
            ..Default::default()
        },
        not_repo,
    }
}

pub fn parse(input: &str) -> Parsed {
    let mut out = Parsed::default();
    let Ok(v) = serde_json::from_str::<Value>(input) else {
        for line in input.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            out.apps.push(Incoming { url: line.to_string(), ..Default::default() });
        }
        return out;
    };
    let list = v.get("apps").and_then(|a| a.as_array()).cloned().or_else(|| v.as_array().cloned()).unwrap_or_default();
    for item in list {
        if let Ok(app) = serde_json::from_value::<TrackedApp>(item.clone()) {
            out.apps.push(Incoming { url: app.repo.web_url(), name: Some(app.name), installed: app.installed_version, options: app.options, not_repo: false });
        } else if let Some(url) = text(&item, "url") {
            out.apps.push(foreign(&item, url));
        } else if let Some(url) = item.as_str() {
            out.apps.push(Incoming { url: url.to_string(), ..Default::default() });
        }
    }
    if v.get("pakyard").is_some() {
        if let Some(ws) = v.get("workspaces").and_then(|w| w.as_array()) {
            out.workspaces = ws.iter().filter_map(|w| serde_json::from_value(w.clone()).ok()).collect();
        }
    }
    out
}

/// Fold what the file says into an app that's already tracked, keeping anything the user set
/// here. True when something changed.
pub fn merge_into(app: &mut TrackedApp, inc: Incoming) -> bool {
    let before = serde_json::to_string(&(&app.installed_version, &app.options)).unwrap_or_default();
    if app.installed_version.is_none() {
        app.installed_version = inc.installed;
    }
    let (o, n) = (&mut app.options, inc.options);
    o.prereleases |= n.prereleases;
    o.track_only |= n.track_only;
    if o.asset_filter.is_none() {
        o.asset_filter = n.asset_filter;
    }
    if o.android_package.is_none() {
        o.android_package = n.android_package;
    }
    before != serde_json::to_string(&(&app.installed_version, &app.options)).unwrap_or_default()
}

/// Projects from an export: add the ones not here yet (and whose folder exists on this
/// device), and add any package managers a known one has gained. True when it changed.
pub fn merge_workspace(have: &mut Vec<Workspace>, w: Workspace) -> bool {
    if let Some(mine) = have.iter_mut().find(|x| x.dir == w.dir) {
        let n = mine.managers.len();
        for m in w.managers {
            if !mine.managers.contains(&m) {
                mine.managers.push(m);
            }
        }
        return mine.managers.len() != n;
    }
    if !std::path::Path::new(&w.dir).is_dir() {
        return false;
    }
    have.push(Workspace { id: crate::store::new_id(), ..w });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_another_updaters_export() {
        let j = r#"{"apps":[{"id":"com.example.app","url":"https://github.com/owner/example","author":"owner","name":"Example",
            "installedVersion":"1.2.0","latestVersion":"1.3.0","apkUrls":"[]","preferredApkIndex":0,
            "additionalSettings":"{\"includePrereleases\":true,\"apkFilterRegEx\":\"arm64\",\"trackOnly\":false}"},
            {"id":"org.fdroid.thing","url":"https://f-droid.org/packages/org.fdroid.thing","name":"Thing","additionalSettings":{}}],
            "settings":{"theme":"dark"}}"#;
        let p = parse(j);
        assert_eq!(p.apps.len(), 2);
        let a = &p.apps[0];
        assert_eq!(a.url, "https://github.com/owner/example");
        assert_eq!(a.name.as_deref(), Some("Example"));
        assert_eq!(a.installed.as_deref(), Some("1.2.0"));
        assert!(a.options.prereleases);
        assert_eq!(a.options.asset_filter.as_deref(), Some("arm64"));
        assert_eq!(a.options.android_package.as_deref(), Some("com.example.app"));
        assert!(p.workspaces.is_empty());
        assert!(!a.not_repo);
        assert!(!p.apps[1].not_repo, "an app's f-droid page can be followed");
    }

    #[test]
    fn web_pages_in_an_export_are_not_repositories() {
        let j = r#"{"apps":[
            {"id":"1","url":"https://pokedaisy.com/releases/latest","name":"PokeDaisy","overrideSource":"HTML","additionalSettings":"{}"},
            {"id":"2","url":"https://git.mythrax-rs.org/Citron-NEO/emulator","name":"citron","overrideSource":"Codeberg",
             "additionalSettings":"{\"appName\":\"Citron Neo\",\"apkFilterRegEx\":\"x86\",\"invertAPKFilter\":true}"},
            {"id":"476086958","url":"https://github.com/StevenMXZ/Adreno-Tools-Drivers","name":"Adreno-Tools-Drivers","overrideSource":"GitHub",
             "additionalSettings":"{\"trackOnly\":true,\"appName\":\"Adreno Tools Drivers\"}"}]}"#;
        let p = parse(j);
        assert!(p.apps[0].not_repo);
        assert!(!p.apps[1].not_repo);
        assert_eq!(p.apps[1].name.as_deref(), Some("Citron Neo"));
        assert_eq!(p.apps[1].options.asset_filter, None, "an inverted filter isn't kept");
        assert!(p.apps[2].options.track_only);
        assert_eq!(p.apps[2].options.android_package, None, "a numeric id isn't a package name");
    }

    /// `PAKYARD_IMPORT_SAMPLE=path cargo test -- --ignored sample_export`: what a real file gives.
    #[test]
    #[ignore]
    fn sample_export() {
        let path = std::env::var("PAKYARD_IMPORT_SAMPLE").expect("PAKYARD_IMPORT_SAMPLE");
        let p = parse(&std::fs::read_to_string(path).unwrap());
        let ok: Vec<_> = p.apps.iter().filter(|a| !a.not_repo && crate::sources::parse(&a.url).is_ok()).collect();
        let bad: Vec<_> = p.apps.iter().filter(|a| a.not_repo || crate::sources::parse(&a.url).is_err()).map(|a| a.name.clone().unwrap_or_default()).collect();
        println!("{} apps: {} trackable, {} not: {bad:?}", p.apps.len(), ok.len(), bad.len());
        println!("track only {}, filters {}, packages {}", ok.iter().filter(|a| a.options.track_only).count(), ok.iter().filter(|a| a.options.asset_filter.is_some()).count(), ok.iter().filter(|a| a.options.android_package.is_some()).count());
    }

    #[test]
    fn links_and_plain_lists() {
        let p = parse("# mine\nhttps://github.com/a/b\n\nhttps://codeberg.org/c/d\n");
        assert_eq!(p.apps.iter().map(|a| a.url.as_str()).collect::<Vec<_>>(), ["https://github.com/a/b", "https://codeberg.org/c/d"]);
        assert_eq!(parse(r#"["https://github.com/a/b"]"#).apps.len(), 1);
    }

    #[test]
    fn merging_keeps_what_is_set_here() {
        let mut app: TrackedApp = serde_json::from_value(serde_json::json!({
            "id": "x", "repo": crate::sources::parse("https://github.com/a/b").unwrap(), "name": "Mine",
            "installedVersion": "2.0", "options": { "assetFilter": "universal" }
        }))
        .unwrap();
        let inc = Incoming {
            url: "https://github.com/a/b".into(),
            name: Some("Theirs".into()),
            installed: Some("1.0".into()),
            options: AppOptions { prereleases: true, asset_filter: Some("arm64".into()), android_package: Some("a.b".into()), track_only: false, ..Default::default() },
            not_repo: false,
        };
        assert!(merge_into(&mut app, inc));
        assert_eq!(app.name, "Mine");
        assert_eq!(app.installed_version.as_deref(), Some("2.0"));
        assert_eq!(app.options.asset_filter.as_deref(), Some("universal"));
        assert_eq!(app.options.android_package.as_deref(), Some("a.b"));
        assert!(app.options.prereleases);
        let same = Incoming { url: "https://github.com/a/b".into(), ..Default::default() };
        assert!(!merge_into(&mut app, same));
    }
}
