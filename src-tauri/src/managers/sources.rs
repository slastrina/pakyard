//! Where package managers get packages from: Homebrew taps, APT repositories and PPAs, dnf
//! repos and Copr projects, Flatpak remotes, Scoop buckets, winget and Chocolatey sources,
//! npm registries, pip indexes, Poetry sources and RubyGems sources. Listing reads the
//! manager's own output or config; adding and removing return the command that does it, so
//! it runs (and asks for a password) like any other change.

use super::*;
use crate::exec::capture;
use anyhow::{anyhow, bail};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub name: String,
    pub url: Option<String>,
}

fn src(name: impl Into<String>, url: Option<String>) -> Source {
    Source { name: name.into(), url: url.filter(|u| !u.is_empty()) }
}

/// What a manager calls its sources, or None when it has none pls can change.
pub fn word(id: &str) -> Option<&'static str> {
    Some(match id {
        "brew" => "taps",
        "apt" | "dnf" | "pacman" | "zypper" => "repositories",
        "flatpak" => "remotes",
        "scoop" => "buckets",
        "winget" | "choco" | "gem" => "sources",
        "npm" | "pnpm" | "yarn" => "registries",
        "pip" => "package indexes",
        "poetry" => "sources",
        _ => return None,
    })
}

/// pnpm and Yarn read npm's .npmrc, so their registries are npm's.
fn owner(id: &str) -> &str {
    match id {
        "pnpm" | "yarn" => "npm",
        x => x,
    }
}

/// Example of what to add, for help and error messages.
pub fn example(id: &str) -> &'static str {
    match owner(id) {
        "brew" => "pls source add user/repo",
        "apt" => "pls source add ppa:user/name",
        "dnf" => "pls source add copr:user/project (or a .repo link)",
        "zypper" => "pls source add <name> <url> --zypper",
        "flatpak" => "pls source add flathub",
        "scoop" => "pls source add extras",
        "winget" => "pls source add <name> <url> --winget",
        "choco" => "pls source add <name> <url> --choco",
        "npm" => "pls source add @scope https://npm.example.com",
        "pip" => "pls source add https://pypi.example.com/simple",
        "poetry" => "pls source add <name> <url> --poetry --dir .",
        "gem" => "pls source add https://gems.example.com",
        "pacman" => "edit /etc/pacman.conf",
        _ => "",
    }
}

fn has(p: &str) -> bool {
    crate::platform::find_program(p).is_some()
}

pub async fn list(id: &str, s: &Scope) -> Result<Vec<Source>> {
    match owner(id) {
        "brew" => {
            let out = capture(&Cmd::new("brew", &["tap-info", "--installed", "--json"])).await?;
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&out.stdout) {
                return Ok(v
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| Some(src(t["name"].as_str()?, t["remote"].as_str().map(Into::into))))
                    .collect());
            }
            let out = capture(&Cmd::new("brew", &["tap"])).await?.stdout_or_err()?;
            Ok(out.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| src(l, None)).collect())
        }
        "apt" => Ok(apt_files().into_iter().map(|(name, _, url)| src(name, url)).collect()),
        "dnf" => {
            let out = capture(&Cmd::new("dnf", &["repolist", "--enabled"])).await?.stdout_or_err()?;
            Ok(parse_repolist(&out))
        }
        "zypper" => {
            let out = capture(&Cmd::new("zypper", &["--quiet", "repos", "--uri"])).await?.stdout_or_err()?;
            Ok(super::linux::zypper_table(&out)
                .iter()
                .filter(|r| super::table::cell(r, "Enabled").is_none_or(|e| !e.starts_with('N')))
                .filter_map(|r| Some(src(super::table::cell(r, "Alias")?, super::table::cell(r, "URI").map(Into::into))))
                .collect())
        }
        "pacman" => Ok(parse_pacman_conf(&std::fs::read_to_string("/etc/pacman.conf").unwrap_or_default())),
        "flatpak" => {
            let out = capture(&Cmd::new("flatpak", &["remotes", "--columns=name,url"])).await?.stdout_or_err()?;
            Ok(out
                .lines()
                .filter_map(|l| {
                    let mut f = l.split('\t').map(str::trim);
                    let name = f.next().filter(|n| !n.is_empty() && *n != "Name")?;
                    Some(src(name, f.next().map(Into::into)))
                })
                .collect())
        }
        "scoop" => {
            let out = capture(&Cmd::new("scoop", &["bucket", "list"])).await?.stdout_or_err()?;
            Ok(super::table::parse(&out, &["Name", "Source"])
                .into_iter()
                .filter_map(|row| {
                    let get = |k: &str| row.iter().find(|(c, _)| c == k).map(|(_, v)| v.clone());
                    Some(src(get("Name")?, get("Source")))
                })
                .collect())
        }
        "winget" => {
            let out = capture(&Cmd::new("winget", &["source", "list"])).await?.stdout_or_err()?;
            Ok(super::table::parse(&out, &["Name", "Argument"])
                .into_iter()
                .filter_map(|row| {
                    let get = |k: &str| row.iter().find(|(c, _)| c == k).map(|(_, v)| v.clone());
                    Some(src(get("Name").filter(|n| !n.starts_with('-'))?, get("Argument")))
                })
                .collect())
        }
        "choco" => {
            let out = capture(&Cmd::new("choco", &["source", "list", "--limit-output"])).await?.stdout_or_err()?;
            Ok(out
                .lines()
                .filter_map(|l| {
                    let mut f = l.split('|');
                    let name = f.next().filter(|n| !n.trim().is_empty())?;
                    Some(src(name.trim(), f.next().map(|u| u.trim().into())))
                })
                .collect())
        }
        "npm" => {
            let out = capture(&Cmd::new("npm", &["config", "list", "--json"]).cwd(s.dir.as_ref())).await?.stdout_or_err()?;
            Ok(parse_npm_config(&out))
        }
        "pip" => {
            let out = capture(&super::dev::pip(s, &["config", "list"])?).await?.stdout_or_err()?;
            Ok(parse_pip_config(&out))
        }
        "poetry" => {
            let dir = s.dir.as_ref().ok_or_else(|| anyhow!("Poetry sources belong to a project: add --dir <folder>"))?;
            let out = capture(&Cmd::new("poetry", &["source", "show"]).cwd(Some(dir))).await?;
            Ok(parse_poetry_sources(&out.stdout))
        }
        "gem" => {
            let out = capture(&Cmd::new("gem", &["sources"])).await?.stdout_or_err()?;
            Ok(out.lines().map(str::trim).filter(|l| l.contains("://")).map(|l| src(l, Some(l.into()))).collect())
        }
        _ => bail!("pls can't change where {id} gets packages from"),
    }
}

/// The command that adds `name` (and `url`, for managers that want both).
pub async fn add(id: &str, s: &Scope, name: &str, url: Option<&str>) -> Result<Cmd> {
    let name = name.trim();
    match owner(id) {
        "brew" => {
            let tap = name.trim_start_matches("https://github.com/").trim_end_matches(".git");
            if tap.split('/').count() != 2 {
                bail!("A Homebrew tap is user/repo, like {}", "pls source add slastrina/tap");
            }
            let mut c = Cmd::new("brew", &["tap", &tap.replace("/homebrew-", "/")]);
            if let Some(u) = url {
                c = c.arg(u);
            }
            Ok(c)
        }
        "apt" => {
            if url.is_some() {
                bail!("Give APT one thing: ppa:user/name, or the whole \"deb …\" line in quotes");
            }
            Ok(Cmd::new("add-apt-repository", &["-y", name]).elevated())
        }
        "dnf" => {
            let spec = url.unwrap_or(name);
            if spec.contains("://") {
                return Ok(if has("dnf5") {
                    Cmd::new("dnf", &["config-manager", "addrepo", &format!("--from-repofile={spec}")])
                } else {
                    Cmd::new("dnf", &["config-manager", "--add-repo", spec])
                }
                .elevated());
            }
            let copr = name.strip_prefix("copr:").unwrap_or(name);
            if copr.split('/').count() != 2 {
                bail!("dnf takes a Copr project (copr:user/project) or a link to a .repo file");
            }
            Ok(Cmd::new("dnf", &["copr", "enable", "-y", copr]).elevated())
        }
        "zypper" => match url {
            Some(u) => Ok(Cmd::new("zypper", &["--non-interactive", "addrepo", "--refresh", u, name]).elevated()),
            None => bail!("Zypper needs a name and a link: pls source add <name> <url> --zypper"),
        },
        "flatpak" => {
            let (name, url) = match url {
                Some(u) => (name.to_string(), u.to_string()),
                None if name.eq_ignore_ascii_case("flathub") => ("flathub".into(), "https://dl.flathub.org/repo/flathub.flatpakrepo".into()),
                None if name.contains("://") => {
                    let stem = name.rsplit('/').next().unwrap_or(name).trim_end_matches(".flatpakrepo").to_string();
                    (stem, name.to_string())
                }
                None => bail!("Flatpak needs a name and a link: pls source add <name> <url.flatpakrepo>"),
            };
            Ok(Cmd::new("flatpak", &["remote-add", "--if-not-exists", &name, &url]))
        }
        "scoop" => {
            let mut c = Cmd::new("scoop", &["bucket", "add", name]);
            if let Some(u) = url {
                c = c.arg(u);
            }
            Ok(c)
        }
        "winget" => {
            let u = url.ok_or_else(|| anyhow!("winget needs a name and a link: pls source add <name> <url> --winget"))?;
            Ok(Cmd::new("winget", &["source", "add", "--name", name, "--arg", u, "--accept-source-agreements"]).elevated())
        }
        "choco" => {
            let u = url.ok_or_else(|| anyhow!("Chocolatey needs a name and a link: pls source add <name> <url> --choco"))?;
            Ok(Cmd::new("choco", &["source", "add", &format!("--name={name}"), &format!("--source={u}"), "-y"]).elevated())
        }
        "npm" => {
            let (key, u) = match url {
                Some(u) if name.starts_with('@') => (format!("{name}:registry"), u),
                Some(u) => bail!("npm registries are for a @scope ({name} isn't one); to replace the default, give just the link: {u}"),
                None if name.contains("://") => ("registry".into(), name),
                None => bail!("npm needs a link: pls source add @scope <url>, or pls source add <url> for every package"),
            };
            Ok(Cmd::new("npm", &["config", "set", &key, u])
                .args_if(s.dir.is_some(), &["--location", "project"])
                .cwd(s.dir.as_ref()))
        }
        "pip" => {
            let u = url.unwrap_or(name);
            if !u.contains("://") {
                bail!("pip needs a link to a package index, like https://pypi.example.com/simple");
            }
            let mut extra: Vec<String> = list("pip", s).await.unwrap_or_default().into_iter().filter(|x| x.name == "extra-index-url").filter_map(|x| x.url).collect();
            if extra.iter().any(|e| e == u) {
                bail!("{u} is already one of pip's indexes");
            }
            extra.push(u.to_string());
            super::dev::pip(s, &["config", "set", "global.extra-index-url", &extra.join(" ")])
        }
        "poetry" => {
            let dir = s.dir.as_ref().ok_or_else(|| anyhow!("Poetry sources belong to a project: add --dir <folder>"))?;
            let u = url.ok_or_else(|| anyhow!("Poetry needs a name and a link: pls source add <name> <url> --poetry"))?;
            Ok(Cmd::new("poetry", &["source", "add", "--priority=supplemental", name, u]).cwd(Some(dir)))
        }
        "gem" => {
            let u = url.unwrap_or(name);
            if !u.contains("://") {
                bail!("RubyGems needs a link, like https://gems.example.com");
            }
            Ok(Cmd::new("gem", &["sources", "--add", u]))
        }
        "pacman" => bail!("pacman's repositories live in /etc/pacman.conf: add a [section] there"),
        _ => bail!("pls can't change where {id} gets packages from"),
    }
}

pub async fn remove(id: &str, s: &Scope, name: &str) -> Result<Cmd> {
    let name = name.trim();
    match owner(id) {
        "brew" => Ok(Cmd::new("brew", &["untap", name])),
        "apt" => {
            if name.starts_with("ppa:") || name.contains(' ') {
                return Ok(Cmd::new("add-apt-repository", &["-y", "--remove", name]).elevated());
            }
            let file = apt_files().into_iter().find(|(n, _, _)| n == name).map(|(_, f, _)| f);
            let file = file.ok_or_else(|| anyhow!("There's no APT repository called {name}. See pls sources --apt"))?;
            Ok(Cmd::new("rm", &["-f", &file]).elevated())
        }
        "dnf" => {
            let copr = name.strip_prefix("copr:").unwrap_or(name);
            if copr.split('/').count() == 2 {
                return Ok(Cmd::new("dnf", &["copr", "remove", "-y", copr]).elevated());
            }
            let file = format!("/etc/yum.repos.d/{name}.repo");
            if Path::new(&file).exists() {
                return Ok(Cmd::new("rm", &["-f", &file]).elevated());
            }
            Ok(if has("dnf5") {
                Cmd::new("dnf", &["config-manager", "setopt", &format!("{name}.enabled=0")])
            } else {
                Cmd::new("dnf", &["config-manager", "--set-disabled", name])
            }
            .elevated())
        }
        "zypper" => Ok(Cmd::new("zypper", &["--non-interactive", "removerepo", name]).elevated()),
        "flatpak" => Ok(Cmd::new("flatpak", &["remote-delete", name])),
        "scoop" => Ok(Cmd::new("scoop", &["bucket", "rm", name])),
        "winget" => Ok(Cmd::new("winget", &["source", "remove", "--name", name]).elevated()),
        "choco" => Ok(Cmd::new("choco", &["source", "remove", &format!("--name={name}"), "-y"]).elevated()),
        "npm" => {
            let key = if name.starts_with('@') {
                format!("{name}:registry")
            } else if name == "registry" || name.contains("://") {
                "registry".into()
            } else {
                bail!("Name the @scope, or say registry to go back to the default")
            };
            Ok(Cmd::new("npm", &["config", "delete", &key])
                .args_if(s.dir.is_some(), &["--location", "project"])
                .cwd(s.dir.as_ref()))
        }
        "pip" => {
            let all = list("pip", s).await.unwrap_or_default();
            if all.iter().any(|x| x.name == "index-url" && x.url.as_deref() == Some(name)) || name == "index-url" {
                return super::dev::pip(s, &["config", "unset", "global.index-url"]);
            }
            let extra: Vec<String> = all.into_iter().filter(|x| x.name == "extra-index-url").filter_map(|x| x.url).collect();
            if !extra.iter().any(|e| e == name) {
                bail!("{name} isn't one of pip's indexes. See pls sources --pip");
            }
            let rest: Vec<String> = extra.into_iter().filter(|e| e != name).collect();
            if rest.is_empty() {
                super::dev::pip(s, &["config", "unset", "global.extra-index-url"])
            } else {
                super::dev::pip(s, &["config", "set", "global.extra-index-url", &rest.join(" ")])
            }
        }
        "poetry" => {
            let dir = s.dir.as_ref().ok_or_else(|| anyhow!("Poetry sources belong to a project: add --dir <folder>"))?;
            Ok(Cmd::new("poetry", &["source", "remove", name]).cwd(Some(dir)))
        }
        "gem" => Ok(Cmd::new("gem", &["sources", "--remove", name])),
        "pacman" => bail!("pacman's repositories live in /etc/pacman.conf: remove the [section] there"),
        _ => bail!("pls can't change where {id} gets packages from"),
    }
}

/// Which manager a source most likely belongs to, from how it's written, among the
/// managers installed here.
pub fn guess(spec: &str, url: Option<&str>, installed: &[&str]) -> Option<&'static str> {
    let on = |m: &str| installed.contains(&m);
    let pick = |m: &'static str| on(m).then_some(m);
    let s = spec.trim();
    let link = url.unwrap_or(s).to_ascii_lowercase();
    if s.starts_with("ppa:") || s.starts_with("deb ") || s.starts_with("deb-src ") {
        return pick("apt");
    }
    if s.starts_with("copr:") || link.ends_with(".repo") {
        return pick("dnf");
    }
    if s.eq_ignore_ascii_case("flathub") || link.ends_with(".flatpakrepo") {
        return pick("flatpak");
    }
    if s.starts_with('@') {
        return pick("npm");
    }
    if link.contains("/simple") || link.contains("pypi") {
        return pick("pip");
    }
    if link.contains("rubygems") || link.contains("gems.") {
        return pick("gem");
    }
    if !s.contains("://") && s.split('/').count() == 2 {
        return pick("brew").or_else(|| pick("dnf"));
    }
    if url.is_none() && !s.contains("://") && !s.contains('/') {
        return pick("scoop");
    }
    None
}

/// Repositories added under /etc/apt/sources.list.d: (name, file, first URI).
fn apt_files() -> Vec<(String, String, Option<String>)> {
    let Ok(rd) = std::fs::read_dir("/etc/apt/sources.list.d") else { return vec![] };
    let mut out: Vec<_> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?;
            if ext != "list" && ext != "sources" {
                return None;
            }
            let text = std::fs::read_to_string(&p).unwrap_or_default();
            let url = text.lines().map(str::trim).filter(|l| !l.starts_with('#')).find_map(|l| {
                l.strip_prefix("URIs:").map(|u| u.trim().to_string()).or_else(|| l.split_whitespace().find(|w| w.contains("://")).map(String::from))
            });
            Some((p.file_stem()?.to_string_lossy().into_owned(), p.to_string_lossy().into_owned(), url))
        })
        .collect();
    out.sort();
    out
}

/// `dnf repolist`: a "repo id  repo name" header, then one repo per line.
pub fn parse_repolist(text: &str) -> Vec<Source> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with("repo id") && !l.contains("metadata expiration") && !l.starts_with("Updating"))
        .filter_map(|l| l.split_whitespace().next().map(|id| src(id, None)))
        .collect()
}

pub fn parse_pacman_conf(text: &str) -> Vec<Source> {
    let mut out = vec![];
    let mut cur: Option<Source> = None;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') && l.ends_with(']') {
            out.extend(cur.take());
            let name = &l[1..l.len() - 1];
            if name != "options" {
                cur = Some(src(name, None));
            }
        } else if let (Some(c), Some(v)) = (cur.as_mut(), l.strip_prefix("Server").map(|v| v.trim_start_matches([' ', '=']).trim())) {
            c.url.get_or_insert_with(|| v.into());
        }
    }
    out.extend(cur);
    out
}

/// `npm config list --json`: the default registry and every @scope:registry.
pub fn parse_npm_config(json: &str) -> Vec<Source> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let mut out = vec![];
    if let Some(o) = v.as_object() {
        if let Some(r) = o.get("registry").and_then(|x| x.as_str()) {
            out.push(src("registry", Some(r.into())));
        }
        for (k, val) in o {
            if let (Some(scope), Some(u)) = (k.strip_suffix(":registry"), val.as_str()) {
                if scope.starts_with('@') {
                    out.push(src(scope, Some(u.into())));
                }
            }
        }
    }
    out
}

/// `pip config list`: global.index-url='…' and global.extra-index-url='a b'.
pub fn parse_pip_config(text: &str) -> Vec<Source> {
    let mut out = vec![];
    for l in text.lines() {
        let Some((key, val)) = l.split_once('=') else { continue };
        let key = key.rsplit('.').next().unwrap_or(key).trim();
        if key != "index-url" && key != "extra-index-url" {
            continue;
        }
        for u in val.trim().trim_matches(['\'', '"']).split_whitespace() {
            out.push(src(key, Some(u.into())));
        }
    }
    out
}

/// `poetry source show`: blocks of " name : x", " url : y", " priority : z".
pub fn parse_poetry_sources(text: &str) -> Vec<Source> {
    let mut out: Vec<Source> = vec![];
    for l in text.lines() {
        let Some((k, v)) = l.split_once(':') else { continue };
        match k.trim() {
            "name" => out.push(src(v.trim(), None)),
            "url" => {
                if let Some(last) = out.last_mut() {
                    last.url = Some(v.trim().into());
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_the_manager() {
        let all = ["brew", "apt", "dnf", "flatpak", "npm", "pip", "scoop", "gem"];
        assert_eq!(guess("ppa:deadsnakes/ppa", None, &all), Some("apt"));
        assert_eq!(guess("copr:atim/lazygit", None, &all), Some("dnf"));
        assert_eq!(guess("flathub", None, &all), Some("flatpak"));
        assert_eq!(guess("@acme", Some("https://npm.acme.dev"), &all), Some("npm"));
        assert_eq!(guess("https://pypi.acme.dev/simple", None, &all), Some("pip"));
        assert_eq!(guess("slastrina/tap", None, &all), Some("brew"));
        assert_eq!(guess("slastrina/tap", None, &["dnf"]), Some("dnf"));
        assert_eq!(guess("extras", None, &all), Some("scoop"));
        assert_eq!(guess("https://example.com", None, &all), None);
        assert_eq!(guess("ppa:x/y", None, &["brew"]), None);
    }

    #[test]
    fn reads_configs() {
        let pip = "global.index-url='https://a.dev/simple'\nglobal.extra-index-url='https://b.dev/simple https://c.dev/simple'\n";
        let p = parse_pip_config(pip);
        assert_eq!(p.len(), 3);
        assert_eq!(p[2], src("extra-index-url", Some("https://c.dev/simple".into())));

        let npm = r#"{"registry":"https://registry.npmjs.org/","@acme:registry":"https://npm.acme.dev/","save-exact":true}"#;
        let n = parse_npm_config(npm);
        assert_eq!(n, vec![src("registry", Some("https://registry.npmjs.org/".into())), src("@acme", Some("https://npm.acme.dev/".into()))]);

        let pac = "[options]\nHoldPkg = pacman\n[core]\nInclude = /etc/pacman.d/mirrorlist\n[chaotic-aur]\nServer = https://cdn.example/$repo\n";
        let r = parse_pacman_conf(pac);
        assert_eq!(r, vec![src("core", None), src("chaotic-aur", Some("https://cdn.example/$repo".into()))]);

        let dnf = "repo id                    repo name\nfedora                     Fedora 40 - x86_64\ncopr:copr.fedorainfracloud.org:atim:lazygit  Copr repo\n";
        assert_eq!(parse_repolist(dnf).len(), 2);

        let poetry = " name      : acme\n url       : https://pypi.acme.dev/simple\n priority  : supplemental\n";
        assert_eq!(parse_poetry_sources(poetry), vec![src("acme", Some("https://pypi.acme.dev/simple".into()))]);
    }
}
