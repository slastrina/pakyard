//! Homebrew (macOS and Linux) and the Mac App Store via `mas`.

use super::*;
use crate::exec::capture;
use anyhow::bail;
use serde_json::Value;

pub struct Brew;

static BREW: Meta = Meta {
    id: "brew",
    name: "Homebrew",
    program: "brew",
    platforms: MAC_LINUX,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://brew.sh",
    blurb: "Formulae and casks",
    refresh: true,
    system: false,
    search: true,
};

fn is_cask(p: &Package) -> bool {
    p.kind.as_deref() == Some("cask")
}

fn brew_cmd(verb: &str, p: &Package) -> Cmd {
    Cmd::new("brew", &[verb]).args_if(is_cask(p), &["--cask"]).arg(p.id.clone())
}

pub fn parse_brew_info(json: &str) -> Result<Vec<Package>> {
    let v: Value = serde_json::from_str(json)?;
    let mut out = vec![];
    for f in v["formulae"].as_array().into_iter().flatten() {
        // Dependencies pulled in by something else aren't the user's to manage here.
        let requested = f["installed"][0]["installed_on_request"].as_bool().unwrap_or(true);
        out.push(Package {
            id: f["name"].as_str().unwrap_or_default().into(),
            name: f["name"].as_str().unwrap_or_default().into(),
            version: f["installed"][0]["version"].as_str().map(Into::into),
            latest: f["versions"]["stable"].as_str().map(Into::into),
            description: f["desc"].as_str().map(Into::into),
            kind: Some(if requested { "formula" } else { "dependency" }.into()),
                held: false,
                security: None,
        });
    }
    for c in v["casks"].as_array().into_iter().flatten() {
        let token = c["token"].as_str().unwrap_or_default();
        out.push(Package {
            id: token.into(),
            name: c["name"][0].as_str().unwrap_or(token).into(),
            version: c["installed"].as_str().map(Into::into),
            latest: c["version"].as_str().map(Into::into),
            description: c["desc"].as_str().map(Into::into),
            kind: Some("cask".into()),
                held: false,
                security: None,
        });
    }
    Ok(out)
}

pub fn parse_brew_outdated(json: &str) -> Result<Vec<Package>> {
    let v: Value = serde_json::from_str(json)?;
    let mut out = vec![];
    for (key, kind) in [("formulae", "formula"), ("casks", "cask")] {
        for f in v[key].as_array().into_iter().flatten() {
            let installed = match &f["installed_versions"] {
                Value::Array(a) => a.last().and_then(|x| x.as_str()).map(String::from),
                Value::String(s) => Some(s.clone()),
                _ => None,
            };
            let name = f["name"].as_str().unwrap_or_default();
            out.push(Package {
                id: name.into(),
                name: name.into(),
                version: installed,
                latest: f["current_version"].as_str().map(Into::into),
                description: None,
                kind: Some(kind.into()),
                held: false,
                security: None,
            });
        }
    }
    Ok(out)
}

/// One kind's `brew search --formula|--cask` output: names, a ✔ on installed ones, and a
/// "==>" heading when printed to a terminal.
pub fn parse_brew_names(text: &str, kind: &str) -> Vec<Package> {
    text.lines()
        .filter(|l| !l.starts_with("==>"))
        .flat_map(str::split_whitespace)
        .map(|n| n.trim_end_matches('✔'))
        .filter(|n| !n.is_empty())
        .map(|n| Package { kind: Some(kind.into()), ..Package::new(n, None) })
        .collect()
}

#[async_trait]
impl Manager for Brew {
    fn meta(&self) -> &'static Meta {
        &BREW
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("brew", &["info", "--json=v2", "--installed"])).await?.stdout_or_err()?;
        parse_brew_info(&out)
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("brew", &["outdated", "--json=v2"])).await?;
        // brew outdated exits non-zero when anything is outdated on some versions.
        if out.stdout.trim_start().starts_with('{') {
            return parse_brew_outdated(&out.stdout);
        }
        parse_brew_outdated(&out.stdout_or_err()?)
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        // Piped, brew drops the Formulae/Casks headings, so ask for each kind on its own.
        let (fc, cc) = (Cmd::new("brew", &["search", "--formula", q]), Cmd::new("brew", &["search", "--cask", q]));
        let (f, c) = tokio::join!(capture(&fc), capture(&cc));
        let mut out = vec![];
        for (r, kind) in [(f, "formula"), (c, "cask")] {
            let text = r?.stdout;
            out.extend(parse_brew_names(&text, kind));
        }
        Ok(out)
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(brew_cmd("install", p))
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(brew_cmd("uninstall", p))
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => brew_cmd("upgrade", p),
            None => Cmd::new("brew", &["upgrade"]),
        })
    }
    fn refresh(&self) -> Option<Cmd> {
        Some(Cmd::new("brew", &["update"]))
    }
}

pub struct Mas;

static MAS: Meta = Meta {
    id: "mas",
    name: "App Store",
    program: "mas",
    platforms: MAC,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://github.com/mas-cli/mas",
    blurb: "Mac App Store apps (via mas)",
    refresh: false,
    system: false,
    search: true,
};

/// "497799835  Xcode  (15.2)" or "497799835 Xcode (15.1 -> 15.2)".
pub fn parse_mas(text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let (id, rest) = l.split_once(char::is_whitespace)?;
            if !id.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let rest = rest.trim();
            let (name, ver) = match rest.rfind('(') {
                Some(i) => (rest[..i].trim(), rest[i + 1..].trim_end_matches(')').trim()),
                None => (rest, ""),
            };
            let (version, latest) = match ver.split_once("->") {
                Some((a, b)) => (Some(a.trim().to_string()), Some(b.trim().to_string())),
                None if !ver.is_empty() => (Some(ver.to_string()), None),
                None => (None, None),
            };
            Some(Package { id: id.into(), name: name.into(), version, latest, description: None, kind: None, held: false, security: None })
        })
        .collect()
}

/// `mas list --json`: one object per app (or an array). mas reads Spotlight, which keeps an app
/// for a while after it's deleted, so entries whose bundle is gone or in the Trash are dropped.
pub fn parse_mas_json(text: &str, exists: impl Fn(&str) -> bool) -> Option<Vec<Package>> {
    let mut out = vec![];
    for v in serde_json::Deserializer::from_str(text).into_iter::<Value>() {
        let v = v.ok()?;
        let items = match v {
            Value::Array(a) => a,
            o => vec![o],
        };
        for o in items {
            let id = o["adamID"].as_u64().map(|n| n.to_string()).or_else(|| o["adamID"].as_str().map(String::from))?;
            if let Some(path) = o["path"].as_str() {
                if path.contains("/.Trash/") || !exists(path) {
                    continue;
                }
            }
            let name = o["name"].as_str().or(o["displayName"].as_str()).unwrap_or(&id).trim_end_matches(".app").to_string();
            out.push(Package { id, name, version: o["version"].as_str().map(String::from), ..Default::default() });
        }
    }
    Some(out)
}

/// Where an App Store app is, from `mas list --json`: only an app in an Applications folder.
fn mas_path(text: &str, id: &str) -> Option<String> {
    serde_json::Deserializer::from_str(text)
        .into_iter::<Value>()
        .map_while(|v| v.ok())
        .flat_map(|v| match v {
            Value::Array(a) => a,
            o => vec![o],
        })
        .filter(|o| o["adamID"].as_u64().map(|n| n.to_string()).as_deref().or(o["adamID"].as_str()) == Some(id))
        .filter_map(|o| o["path"].as_str().map(String::from))
        .find(|p| {
            let p = std::path::Path::new(p);
            p.extension().is_some_and(|e| e == "app") && p.parent().is_some_and(|d| d.ends_with("Applications"))
        })
}

async fn mas_installed() -> Result<Vec<Package>> {
    let json = capture(&Cmd::new("mas", &["list", "--json"])).await;
    if let Ok(o) = &json {
        if o.ok() {
            if let Some(list) = parse_mas_json(&o.stdout, |p| std::path::Path::new(p).exists()) {
                return Ok(list);
            }
        }
    }
    // Older mas without --json.
    Ok(parse_mas(&capture(&Cmd::new("mas", &["list"])).await?.stdout_or_err()?))
}

#[async_trait]
impl Manager for Mas {
    // mas changes apps as root only. Left to itself it calls sudo, which can't ask for a
    // password without a terminal.
    fn meta(&self) -> &'static Meta {
        &MAS
    }
    async fn version(&self) -> Option<String> {
        let out = capture(&Cmd::new("mas", &["version"])).await.ok()?;
        Some(format!("mas {}", out.stdout.trim()))
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        mas_installed().await
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = parse_mas(&capture(&Cmd::new("mas", &["outdated"])).await?.stdout_or_err()?);
        // Only apps that are still here (mas can report one that's just been deleted).
        Ok(match mas_installed().await {
            Ok(have) => out.into_iter().filter(|p| have.iter().any(|h| h.id == p.id)).collect(),
            Err(_) => out,
        })
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("mas", &["search", q])).await?;
        // Search lists the store's version, not an installed one.
        Ok(parse_mas(&out.stdout).into_iter().map(|p| Package { latest: p.version, version: None, ..p }).collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("mas", &["install", &p.id]).elevated())
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        if p.id.is_empty() {
            bail!("Unknown app");
        }
        // macOS keeps other programs, root included, from moving these apps to the Trash, so
        // `mas uninstall` fails. Finder may.
        #[cfg(target_os = "macos")]
        if let Some(mas) = crate::platform::find_program("mas") {
            let list = std::process::Command::new(mas).args(["list", "--json"]).output();
            if let Some(path) = list.ok().and_then(|o| mas_path(&String::from_utf8_lossy(&o.stdout), &p.id)).filter(|p| std::path::Path::new(p).exists()) {
                return Ok(Cmd::new("/usr/bin/osascript", &crate::launch::finder_trash(&path)).labelled(format!("Finder: move \"{path}\" to the Trash")));
            }
        }
        Ok(Cmd::new("mas", &["uninstall", &p.id]).elevated())
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => Cmd::new("mas", &["upgrade", &p.id]),
            None => Cmd::new("mas", &["upgrade"]),
        }
        .elevated())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brew_outdated() {
        let j = r#"{"formulae":[{"name":"git","installed_versions":["2.42.0"],"current_version":"2.43.0","pinned":false}],"casks":[{"name":"firefox","installed_versions":"120.0","current_version":"121.0"}]}"#;
        let p = parse_brew_outdated(j).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].latest.as_deref(), Some("2.43.0"));
        assert_eq!(p[1].kind.as_deref(), Some("cask"));
        assert_eq!(p[1].version.as_deref(), Some("120.0"));
    }

    #[test]
    fn brew_search() {
        let p = parse_brew_names("==> Formulae\nwget ✔\nwget2\n", "formula");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].id, "wget");
        assert_eq!(parse_brew_names("firefox\nfirefox@esr\n", "cask")[1].kind.as_deref(), Some("cask"));
    }

    #[test]
    fn mas_lines() {
        let p = parse_mas("497799835  Xcode  (15.1 -> 15.2)\n409183694 Keynote (13.2)\n");
        assert_eq!(p[0].name, "Xcode");
        assert_eq!(p[0].latest.as_deref(), Some("15.2"));
        assert_eq!(p[1].version.as_deref(), Some("13.2"));
    }

    #[test]
    fn mas_path_is_the_right_app() {
        let t = r#"{"adamID":1,"path":"/Applications/One.app"}
{"adamID":361285480,"name":"Keynote.app","path":"/Users/x/.Trash/Keynote.app"}
{"adamID":361285480,"name":"Keynote.app","path":"/Applications/Keynote Creator Studio.app"}"#;
        assert_eq!(mas_path(t, "361285480").as_deref(), Some("/Applications/Keynote Creator Studio.app"));
        assert_eq!(mas_path(t, "36128548"), None);
        assert_eq!(mas_path(r#"[{"adamID":"2","path":"/Library/Two.app"}]"#, "2"), None);
    }

    #[test]
    fn mas_json_drops_deleted_apps() {
        let t = r#"{"adamID":497799835,"name":"Xcode","path":"/Applications/Xcode.app","version":"16.2"}
{"adamID":682658836,"name":"GarageBand","path":"/Applications/GarageBand.app","version":"10.4"}
{"adamID":408981434,"name":"iMovie","path":"/Users/me/.Trash/iMovie.app","version":"10.4"}
"#;
        let p = parse_mas_json(t, |path| path == "/Applications/Xcode.app" || path.contains(".Trash")).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].id, "497799835");
        assert_eq!(p[0].version.as_deref(), Some("16.2"));
        assert!(parse_mas_json("[]", |_| true).unwrap().is_empty());
    }
}
