//! apt, dnf, pacman, Flatpak and Snap.

use super::table::{cell, parse as table};
use super::*;
use crate::exec::capture;

pub struct Apt;

static APT: Meta = Meta {
    id: "apt",
    name: "APT",
    program: "apt-get",
    platforms: LINUX,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://wiki.debian.org/Apt",
    blurb: "Debian and Ubuntu packages",
    refresh: true,
    system: false,
    search: true,
};

/// `apt list --upgradable`: "firefox/jammy-updates 121.0 amd64 [upgradable from: 120.0]".
pub fn parse_apt_upgradable(text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once('/')?;
            let mut f = rest.split_whitespace();
            let _suite = f.next()?;
            let latest = f.next()?.to_string();
            let from = l.split("upgradable from:").nth(1).map(|s| s.trim().trim_end_matches(']').to_string());
            Some(Package { latest: Some(latest), ..Package::new(name, from) })
        })
        .collect()
}

#[async_trait]
impl Manager for Apt {
    fn meta(&self) -> &'static Meta {
        &APT
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        // Only what the user asked for, not every library it pulled in.
        let manual = capture(&Cmd::new("apt-mark", &["showmanual"])).await?.stdout;
        let wanted: std::collections::HashSet<&str> = manual.lines().map(str::trim).collect();
        let out = capture(&Cmd::new("dpkg-query", &["-W", "-f=${Package}\t${Version}\t${binary:Summary}\n"]))
            .await?
            .stdout_or_err()?;
        Ok(out
            .lines()
            .filter_map(|l| {
                let mut f = l.splitn(3, '\t');
                let name = f.next()?;
                let version = f.next().map(String::from);
                let desc = f.next().map(String::from);
                Some(Package {
                    description: desc,
                    kind: Some(if wanted.contains(name) { "manual" } else { "dependency" }.into()),
                    ..Package::new(name, version)
                })
            })
            .collect())
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("apt", &["list", "--upgradable"])).await?;
        Ok(parse_apt_upgradable(&out.stdout))
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("apt-cache", &["search", "--names-only", q])).await?;
        Ok(out
            .stdout
            .lines()
            .take(200)
            .filter_map(|l| {
                let (name, desc) = l.split_once(" - ")?;
                Some(Package { description: Some(desc.into()), ..Package::new(name, None) })
            })
            .collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("apt-get", &["install", "-y", &p.id]).elevated())
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("apt-get", &["remove", "-y", &p.id]).elevated())
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => Cmd::new("apt-get", &["install", "--only-upgrade", "-y", &p.id]),
            None => Cmd::new("apt-get", &["upgrade", "-y"]),
        }
        .elevated())
    }
    fn refresh(&self) -> Option<Cmd> {
        Some(Cmd::new("apt-get", &["update"]).elevated())
    }
}

pub struct Dnf;

static DNF: Meta = Meta {
    id: "dnf",
    name: "DNF",
    program: "dnf",
    platforms: LINUX,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://dnf.readthedocs.io",
    blurb: "Fedora and RHEL packages",
    refresh: true,
    system: false,
    search: true,
};

/// Strip ".x86_64" / ".noarch" from "name.arch".
fn strip_arch(s: &str) -> &str {
    match s.rsplit_once('.') {
        Some((n, a)) if ["x86_64", "noarch", "aarch64", "i686", "armv7hl"].contains(&a) => n,
        _ => s,
    }
}

#[async_trait]
impl Manager for Dnf {
    fn meta(&self) -> &'static Meta {
        &DNF
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("rpm", &["-qa", "--qf", "%{NAME}\t%{VERSION}-%{RELEASE}\t%{SUMMARY}\n"]))
            .await?
            .stdout_or_err()?;
        let mut v: Vec<Package> = out
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.splitn(3, '\t').collect();
                Some(Package {
                    description: f.get(2).map(|s| s.to_string()),
                    ..Package::new(*f.first()?, f.get(1).map(|s| s.to_string()))
                })
            })
            .collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(v)
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        // Exit code 100 means "updates available"; the list is on stdout either way.
        let out = capture(&Cmd::new("dnf", &["check-update", "-q"])).await?;
        Ok(out
            .stdout
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() != 3 || l.starts_with(' ') {
                    return None;
                }
                Some(Package { latest: Some(f[1].into()), ..Package::new(strip_arch(f[0]), None) })
            })
            .collect())
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("dnf", &["search", "-q", q])).await?;
        Ok(out
            .stdout
            .lines()
            .filter_map(|l| {
                let (name, desc) = l.split_once(" : ")?;
                Some(Package { description: Some(desc.trim().into()), ..Package::new(strip_arch(name.trim()), None) })
            })
            .collect())
    }
    async fn chosen(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("dnf", &["repoquery", "-q", "--userinstalled", "--qf", "%{name}\n"])).await?.stdout_or_err()?;
        let mut names: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        names.sort_unstable();
        names.dedup();
        Ok(names.into_iter().map(|n| Package::new(n, None)).collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("dnf", &["install", "-y", &p.id]).elevated())
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("dnf", &["remove", "-y", &p.id]).elevated())
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => Cmd::new("dnf", &["upgrade", "-y", &p.id]),
            None => Cmd::new("dnf", &["upgrade", "-y"]),
        }
        .elevated())
    }
    fn refresh(&self) -> Option<Cmd> {
        Some(Cmd::new("dnf", &["makecache"]).elevated())
    }
}

pub struct Zypper;

static ZYPPER: Meta = Meta {
    id: "zypper",
    name: "Zypper",
    program: "zypper",
    platforms: LINUX,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://en.opensuse.org/Portal:Zypper",
    blurb: "openSUSE and SUSE packages",
    refresh: true,
    system: false,
    search: true,
};

/// Zypper's tables: a header row, a "--+--" rule, then rows, with " | " between columns.
pub fn zypper_table(text: &str) -> Vec<Vec<(String, String)>> {
    let mut head: Vec<String> = vec![];
    let mut last: Vec<String> = vec![];
    let mut rows = vec![];
    for l in text.lines() {
        let cells: Vec<String> = l.split('|').map(|c| c.trim().to_string()).collect();
        if l.starts_with('-') && l.contains("-+-") {
            head = std::mem::take(&mut last);
        } else if !head.is_empty() && cells.len() == head.len() {
            rows.push(head.iter().cloned().zip(cells).collect());
        } else {
            last = cells;
        }
    }
    rows
}

fn zypper(args: &[&str]) -> Cmd {
    Cmd::new("zypper", &["--non-interactive", "--quiet"]).args_if(true, args)
}

/// Tumbleweed and Slowroll move as a whole: `dup`, not `update`.
fn rolling(os_release: &str) -> bool {
    os_release.lines().any(|l| l.starts_with("ID=") && (l.contains("tumbleweed") || l.contains("slowroll")))
}

#[async_trait]
impl Manager for Zypper {
    fn meta(&self) -> &'static Meta {
        &ZYPPER
    }
    async fn list(&self, s: &Scope) -> Result<Vec<Package>> {
        Dnf.list(s).await
    }
    async fn chosen(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&zypper(&["packages", "--userinstalled"])).await?.stdout_or_err()?;
        Ok(zypper_table(&out).iter().filter(|r| cell(r, "S").is_some_and(|s| s.starts_with('i'))).filter_map(|r| Some(Package::new(cell(r, "Name")?, cell(r, "Version").map(Into::into)))).collect())
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&zypper(&["list-updates"])).await?.stdout_or_err()?;
        Ok(zypper_table(&out)
            .iter()
            .filter_map(|r| {
                Some(Package {
                    latest: cell(r, "Available Version").map(Into::into),
                    ..Package::new(cell(r, "Name")?, cell(r, "Current Version").map(Into::into))
                })
            })
            .collect())
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        // Exit code 104 means nothing matched.
        let out = capture(&zypper(&["search", "--type", "package", q])).await?;
        Ok(zypper_table(&out.stdout)
            .iter()
            .filter_map(|r| Some(Package { description: cell(r, "Summary").map(Into::into), ..Package::new(cell(r, "Name")?, None) }))
            .collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("zypper", &["--non-interactive", "install", &p.id]).elevated())
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("zypper", &["--non-interactive", "remove", &p.id]).elevated())
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        let whole = if rolling(&std::fs::read_to_string("/etc/os-release").unwrap_or_default()) { "dup" } else { "update" };
        Ok(match p {
            Some(p) => Cmd::new("zypper", &["--non-interactive", "update", &p.id]),
            None => Cmd::new("zypper", &["--non-interactive", whole]),
        }
        .elevated())
    }
    fn refresh(&self) -> Option<Cmd> {
        Some(Cmd::new("zypper", &["--non-interactive", "refresh"]).elevated())
    }
}

pub struct Pacman;

static PACMAN: Meta = Meta {
    id: "pacman",
    name: "pacman",
    program: "pacman",
    platforms: LINUX,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://wiki.archlinux.org/title/Pacman",
    blurb: "Arch Linux packages",
    refresh: true,
    system: false,
    search: true,
};

#[async_trait]
impl Manager for Pacman {
    fn meta(&self) -> &'static Meta {
        &PACMAN
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        // -e: explicitly installed.
        let out = capture(&Cmd::new("pacman", &["-Qe"])).await?.stdout_or_err()?;
        Ok(out
            .lines()
            .filter_map(|l| {
                let (n, v) = l.split_once(' ')?;
                Some(Package::new(n, Some(v.into())))
            })
            .collect())
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        // "name 1.0-1 -> 1.1-1"; exit 1 when there's nothing to upgrade.
        let out = capture(&Cmd::new("pacman", &["-Qu"])).await?;
        Ok(out
            .stdout
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                (f.len() >= 4 && f[2] == "->")
                    .then(|| Package { latest: Some(f[3].into()), ..Package::new(f[0], Some(f[1].into())) })
            })
            .collect())
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("pacman", &["-Ss", q])).await?;
        let mut v: Vec<Package> = vec![];
        for l in out.stdout.lines() {
            if l.starts_with(' ') {
                if let Some(last) = v.last_mut() {
                    last.description = Some(l.trim().into());
                }
            } else if let Some((name, rest)) = l.split_once(' ') {
                let id = name.split('/').nth(1).unwrap_or(name);
                v.push(Package {
                    latest: rest.split_whitespace().next().map(Into::into),
                    ..Package::new(id, None)
                });
            }
        }
        Ok(v)
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("pacman", &["-S", "--noconfirm", &p.id]).elevated())
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("pacman", &["-R", "--noconfirm", &p.id]).elevated())
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        // Arch doesn't support partial upgrades: upgrading one package means upgrading all.
        let _ = p;
        Ok(Cmd::new("pacman", &["-Syu", "--noconfirm"]).elevated())
    }
    fn refresh(&self) -> Option<Cmd> {
        Some(Cmd::new("pacman", &["-Sy"]).elevated())
    }
}

pub struct Flatpak;

static FLATPAK: Meta = Meta {
    id: "flatpak",
    name: "Flatpak",
    program: "flatpak",
    platforms: LINUX,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://flathub.org",
    blurb: "Sandboxed desktop apps",
    refresh: false,
    system: false,
    search: true,
};

fn tab_rows(text: &str) -> Vec<Vec<&str>> {
    text.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').collect()).collect()
}

#[async_trait]
impl Manager for Flatpak {
    fn meta(&self) -> &'static Meta {
        &FLATPAK
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("flatpak", &["list", "--app", "--columns=application,version,name,description"]))
            .await?
            .stdout_or_err()?;
        Ok(tab_rows(&out)
            .into_iter()
            .filter_map(|f| {
                Some(Package {
                    id: f.first()?.to_string(),
                    version: f.get(1).filter(|s| !s.is_empty()).map(|s| s.to_string()),
                    name: f.get(2).unwrap_or(&f[0]).to_string(),
                    description: f.get(3).map(|s| s.to_string()),
                    ..Default::default()
                })
            })
            .collect())
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("flatpak", &["remote-ls", "--updates", "--app", "--columns=application,version,name"])).await?;
        Ok(tab_rows(&out.stdout)
            .into_iter()
            .filter_map(|f| {
                Some(Package {
                    id: f.first()?.to_string(),
                    latest: Some(f.get(1).filter(|s| !s.is_empty()).unwrap_or(&"newer").to_string()),
                    name: f.get(2).unwrap_or(&f[0]).to_string(),
                    ..Default::default()
                })
            })
            .collect())
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("flatpak", &["search", "--columns=application,version,name,description", q])).await?;
        Ok(tab_rows(&out.stdout)
            .into_iter()
            .filter(|f| f.len() > 1)
            .map(|f| Package {
                id: f[0].into(),
                latest: f.get(1).filter(|s| !s.is_empty()).map(|s| s.to_string()),
                name: f.get(2).unwrap_or(&f[0]).to_string(),
                description: f.get(3).map(|s| s.to_string()),
                ..Default::default()
            })
            .collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("flatpak", &["install", "-y", "--noninteractive", "flathub", &p.id]))
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("flatpak", &["uninstall", "-y", "--noninteractive", &p.id]))
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => Cmd::new("flatpak", &["update", "-y", "--noninteractive", &p.id]),
            None => Cmd::new("flatpak", &["update", "-y", "--noninteractive"]),
        })
    }
}

pub struct Snap;

static SNAP: Meta = Meta {
    id: "snap",
    name: "Snap",
    program: "snap",
    platforms: LINUX,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://snapcraft.io",
    blurb: "Canonical's app store",
    refresh: false,
    system: false,
    search: true,
};

#[async_trait]
impl Manager for Snap {
    fn meta(&self) -> &'static Meta {
        &SNAP
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("snap", &["list"])).await?.stdout_or_err()?;
        Ok(table(&out, &["Name", "Version", "Rev"])
            .into_iter()
            .filter_map(|r| Some(Package::new(cell(&r, "Name")?, cell(&r, "Version").map(Into::into))))
            .collect())
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("snap", &["refresh", "--list"])).await?;
        Ok(table(&out.stdout, &["Name", "Version", "Rev"])
            .into_iter()
            .filter_map(|r| Some(Package { latest: cell(&r, "Version").map(Into::into), ..Package::new(cell(&r, "Name")?, None) }))
            .collect())
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("snap", &["find", q])).await?;
        Ok(table(&out.stdout, &["Name", "Version", "Publisher"])
            .into_iter()
            .filter_map(|r| {
                Some(Package {
                    latest: cell(&r, "Version").map(Into::into),
                    description: cell(&r, "Summary").map(Into::into),
                    ..Package::new(cell(&r, "Name")?, None)
                })
            })
            .collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("snap", &["install", &p.id]).elevated())
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("snap", &["remove", &p.id]).elevated())
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => Cmd::new("snap", &["refresh", &p.id]),
            None => Cmd::new("snap", &["refresh"]),
        }
        .elevated())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zypper_tables() {
        // Leap 15.5 and Tumbleweed, with the warnings zypper prints first.
        let up = "Warning: Repository 'Main Update Repository' metadata expired since 2025-08-30 08:17:31 UTC.\n\n\nS  | Repository | Name     | Current Version | Available Version | Arch\n---+------------+----------+-----------------+-------------------+-------\nv  | Update     | aaa_base | 84.87-150300.10.20.1 | 84.87-150300.10.23.1 | x86_64\n";
        let r = zypper_table(up);
        assert_eq!(r.len(), 1);
        assert_eq!((cell(&r[0], "Name"), cell(&r[0], "Available Version")), (Some("aaa_base"), Some("84.87-150300.10.23.1")));
        let se = "\nS  | Name    | Summary                                  | Type\n---+---------+------------------------------------------+--------\n   | ripgrep | A search tool that combines ag with grep | package\n";
        assert_eq!(cell(&zypper_table(se)[0], "Summary"), Some("A search tool that combines ag with grep"));
        assert!(zypper_table("No matching items found.\n").is_empty());
        assert!(rolling("NAME=\"openSUSE Tumbleweed\"\n# VERSION=\"20261223\"\nID=\"opensuse-tumbleweed\"\n"));
        assert!(!rolling("ID=\"opensuse-leap\"\n"));
    }

    #[test]
    fn apt_upgradable() {
        let p = parse_apt_upgradable("Listing...\nfirefox/jammy-updates 121.0+build1 amd64 [upgradable from: 120.0+build2]\n");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].id, "firefox");
        assert_eq!(p[0].version.as_deref(), Some("120.0+build2"));
        assert_eq!(p[0].latest.as_deref(), Some("121.0+build1"));
    }
}
