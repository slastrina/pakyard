//! winget, Chocolatey and Scoop.

use super::table::{cell, parse as table};
use super::*;
use crate::exec::capture;
use serde_json::Value;

const WINGET_FLAGS: &[&str] = &["--accept-source-agreements", "--disable-interactivity"];

pub struct Winget;

static WINGET: Meta = Meta {
    id: "winget",
    name: "winget",
    program: "winget",
    platforms: WIN,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://learn.microsoft.com/windows/package-manager/",
    blurb: "Windows Package Manager",
    refresh: true,
    system: false,
    search: true,
};

pub fn parse_winget(text: &str) -> Vec<Package> {
    table(text, &["Name", "Id", "Version"])
        .into_iter()
        .filter_map(|r| {
            let id = cell(&r, "Id")?.to_string();
            Some(Package {
                name: cell(&r, "Name").unwrap_or(&id).trim_end_matches('…').to_string(),
                version: cell(&r, "Version").map(Into::into),
                latest: cell(&r, "Available").map(Into::into),
                description: cell(&r, "Source").map(|s| format!("from {s}")),
                kind: None,
                id,
                held: false,
                security: None,
            })
        })
        .collect()
}

#[async_trait]
impl Manager for Winget {
    fn meta(&self) -> &'static Meta {
        &WINGET
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("winget", &["list"]).args_if(true, WINGET_FLAGS)).await?;
        Ok(parse_winget(&out.stdout))
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        // winget exits non-zero when nothing needs upgrading; the table is what matters.
        let out = capture(&Cmd::new("winget", &["upgrade"]).args_if(true, WINGET_FLAGS)).await?;
        Ok(parse_winget(&out.stdout).into_iter().filter(|p| p.latest.is_some()).collect())
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("winget", &["search", q]).args_if(true, WINGET_FLAGS)).await?;
        Ok(parse_winget(&out.stdout).into_iter().map(|p| Package { latest: p.version, version: None, ..p }).collect())
    }
    async fn chosen(&self, s: &Scope) -> Result<Vec<Package>> {
        // `winget list` also shows everything it can't install again (ARP\\…, MSIX\\…).
        Ok(self.list(s).await?.into_iter().filter(|p| !p.id.contains('\\') && !p.id.contains('…')).collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("winget", &["install", "--id", &p.id, "--exact", "--silent", "--accept-package-agreements"])
            .args_if(true, WINGET_FLAGS))
    }
    fn install_version(&self, _s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        Ok(Cmd::new("winget", &["install", "--id", &p.id, "--exact", "--version", v, "--silent", "--force", "--accept-package-agreements"]).args_if(true, WINGET_FLAGS))
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("winget", &["uninstall", "--id", &p.id, "--exact", "--silent"]).args_if(true, WINGET_FLAGS))
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        let base = match p {
            Some(p) => Cmd::new("winget", &["upgrade", "--id", &p.id, "--exact"]),
            None => Cmd::new("winget", &["upgrade", "--all"]),
        };
        Ok(base.args_if(true, &["--silent", "--accept-package-agreements"]).args_if(true, WINGET_FLAGS))
    }
    fn refresh(&self) -> Option<Cmd> {
        Some(Cmd::new("winget", &["source", "update"]))
    }
}

pub struct Choco;

static CHOCO: Meta = Meta {
    id: "choco",
    name: "Chocolatey",
    program: "choco",
    platforms: WIN,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://chocolatey.org",
    blurb: "Community packages for Windows",
    refresh: false,
    system: false,
    search: true,
};

/// `-r` output: `name|version` or `name|current|available|pinned`.
pub fn parse_choco(text: &str, outdated: bool) -> Vec<Package> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.trim().split('|').collect();
            if f.len() < 2 || f[0].is_empty() || f[0].contains(' ') {
                return None;
            }
            Some(Package {
                latest: if outdated { f.get(2).map(|s| s.to_string()) } else { None },
                ..Package::new(f[0], Some(f[1].to_string()))
            })
        })
        .collect()
}

#[async_trait]
impl Manager for Choco {
    fn meta(&self) -> &'static Meta {
        &CHOCO
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        Ok(parse_choco(&capture(&Cmd::new("choco", &["list", "-r"])).await?.stdout_or_err()?, false))
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("choco", &["outdated", "-r"])).await?;
        Ok(parse_choco(&out.stdout, true))
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("choco", &["search", q, "-r", "--page-size=40"])).await?;
        Ok(parse_choco(&out.stdout, false).into_iter().map(|p| Package { latest: p.version, version: None, ..p }).collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("choco", &["install", &p.id, "-y"]).elevated())
    }
    fn install_version(&self, _s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        Ok(Cmd::new("choco", &["install", &p.id, "--version", v, "--allow-downgrade", "-y"]).elevated())
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("choco", &["uninstall", &p.id, "-y"]).elevated())
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(Cmd::new("choco", &["upgrade", p.map(|p| p.id.as_str()).unwrap_or("all"), "-y"]).elevated())
    }
}

pub struct Scoop;

static SCOOP: Meta = Meta {
    id: "scoop",
    name: "Scoop",
    program: "scoop",
    platforms: WIN,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://scoop.sh",
    blurb: "Portable apps, no admin needed",
    refresh: true,
    system: false,
    search: true,
};

#[async_trait]
impl Manager for Scoop {
    fn meta(&self) -> &'static Meta {
        &SCOOP
    }
    async fn version(&self) -> Option<String> {
        crate::platform::find_program("scoop").map(|_| "Scoop".into())
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("scoop", &["export"])).await?.stdout_or_err()?;
        let v: Value = serde_json::from_str(&out)?;
        Ok(v["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let name = a["Name"].as_str()?;
                Some(Package {
                    description: a["Source"].as_str().map(|s| format!("from {s}")),
                    ..Package::new(name, a["Version"].as_str().map(Into::into))
                })
            })
            .collect())
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("scoop", &["status"])).await?;
        Ok(table(&out.stdout, &["Name", "Installed"])
            .into_iter()
            .filter_map(|r| {
                let latest = cell(&r, "Latest Version")?;
                Some(Package {
                    latest: Some(latest.into()),
                    ..Package::new(cell(&r, "Name")?, cell(&r, "Installed Version").map(Into::into))
                })
            })
            .collect())
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("scoop", &["search", q])).await?;
        Ok(table(&out.stdout, &["Name", "Version"])
            .into_iter()
            .filter_map(|r| {
                Some(Package {
                    latest: cell(&r, "Version").map(Into::into),
                    description: cell(&r, "Source").map(|s| format!("in {s}")),
                    ..Package::new(cell(&r, "Name")?, None)
                })
            })
            .collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("scoop", &["install", &p.id]))
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("scoop", &["uninstall", &p.id]))
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(Cmd::new("scoop", &["update", p.map(|p| p.id.as_str()).unwrap_or("*")]))
    }
    fn refresh(&self) -> Option<Cmd> {
        Some(Cmd::new("scoop", &["update"]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choco_lines() {
        let p = parse_choco("git|2.42.0|2.43.0|false\nChocolatey v2.2.2\n", true);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].latest.as_deref(), Some("2.43.0"));
    }
}
