//! Package managers: what's installed, what's out of date, search, and the commands that
//! install, remove and upgrade. System managers (Homebrew, apt, winget, …) work globally;
//! language managers (npm, pip, Poetry, …) also work inside a project folder.

use crate::exec::Cmd;
use crate::platform::Os;
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

mod dev;
pub(crate) use dev::pip_global;
pub mod details;
mod linux;
mod mac;
pub mod sources;
pub mod verify;
mod system;
mod table;
mod windows;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    /// What the manager calls it on the command line (a winget Id, a brew token, …).
    pub id: String,
    /// What people call it, when that differs.
    pub name: String,
    pub version: Option<String>,
    pub latest: Option<String>,
    pub description: Option<String>,
    /// Manager-specific flavour: "cask" / "formula" for Homebrew, "dev" for a dev dependency.
    pub kind: Option<String>,
    /// Out of date, but held by the user: shown apart and left out of "update everything".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// What updating it fixes, when security checks are on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security: Option<crate::security::Security>,
}

impl Package {
    pub fn new(id: impl Into<String>, version: Option<String>) -> Package {
        let id = id.into();
        Package { name: id.clone(), id, version, ..Default::default() }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    pub id: &'static str,
    pub name: &'static str,
    /// The program Pakyard looks for.
    pub program: &'static str,
    pub platforms: &'static [Os],
    /// Can work inside a project folder.
    pub project: bool,
    /// Can work system-wide (false for project-only managers like Poetry).
    pub global: bool,
    /// The files that mark a project folder as this manager's.
    pub markers: &'static [&'static str],
    pub homepage: &'static str,
    pub blurb: &'static str,
    /// Has a "refresh the package index" step (brew update, apt update, …).
    pub refresh: bool,
    /// Operating-system updates rather than a package manager.
    pub system: bool,
    /// Has a searchable catalogue.
    pub search: bool,
}

/// Where a manager is working: system-wide, or inside a project folder.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    pub dir: Option<PathBuf>,
}

impl Scope {
    pub fn global(&self) -> bool {
        self.dir.is_none()
    }
}

#[async_trait]
pub trait Manager: Send + Sync {
    fn meta(&self) -> &'static Meta;
    async fn version(&self) -> Option<String> {
        let out = crate::exec::capture(&Cmd::new(self.meta().program, &["--version"])).await.ok()?;
        let text = if out.stdout.trim().is_empty() { out.stderr } else { out.stdout };
        text.lines().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string())
    }
    async fn list(&self, scope: &Scope) -> Result<Vec<Package>>;
    async fn outdated(&self, scope: &Scope) -> Result<Vec<Package>>;
    /// What the user asked for themselves, without the dependencies that came along: what to
    /// install again on another computer.
    async fn chosen(&self, scope: &Scope) -> Result<Vec<Package>> {
        Ok(self.list(scope).await?.into_iter().filter(|p| p.kind.as_deref() != Some("dependency")).collect())
    }
    async fn search(&self, scope: &Scope, query: &str) -> Result<Vec<Package>>;
    fn install(&self, scope: &Scope, pkg: &Package) -> Result<Cmd>;
    fn uninstall(&self, scope: &Scope, pkg: &Package) -> Result<Cmd>;
    /// Install one exact version, to go back to it. Not every manager keeps old versions.
    fn install_version(&self, _scope: &Scope, _pkg: &Package, _version: &str) -> Result<Cmd> {
        anyhow::bail!("{} only installs the newest version", self.meta().name)
    }
    /// Upgrade one package, or everything when `pkg` is None.
    fn upgrade(&self, scope: &Scope, pkg: Option<&Package>) -> Result<Cmd>;
    fn refresh(&self) -> Option<Cmd> {
        None
    }
    /// A second try when the output says what was missing (cargo's "needs the features …"),
    /// or None. Called once at most, whatever the exit code was.
    fn retry(&self, _cmd: &Cmd, _output: &[String]) -> Option<(Cmd, String)> {
        None
    }
    /// Reads the output of changes (so `pls` passes it through Pakyard).
    fn reads_output(&self) -> bool {
        false
    }
    /// Something the manager knows is wrong after an install or upgrade that looked fine
    /// (cargo: a crate that installed no programs).
    async fn after_change(&self, _scope: &Scope, _pkg: &Package) -> Option<String> {
        None
    }
    /// The project's own environment, when it isn't the folder itself (a Python venv).
    fn check_project(&self, _dir: &PathBuf) -> Result<()> {
        Ok(())
    }
}

pub fn all() -> &'static [&'static dyn Manager] {
    &[
        &system::MacUpdate,
        &system::WinUpdate,
        &system::MsStore,
        &system::Fwupd,
        &system::UbuntuRelease,
        &mac::Brew,
        &mac::Mas,
        &windows::Winget,
        &windows::Choco,
        &windows::Scoop,
        &linux::Apt,
        &linux::Dnf,
        &linux::Zypper,
        &linux::Pacman,
        &linux::Flatpak,
        &linux::Snap,
        &dev::Npm,
        &dev::Pnpm,
        &dev::Yarn,
        &dev::Pip,
        &dev::Pipx,
        &dev::Poetry,
        &dev::Uv,
        &dev::Cargo,
        &dev::Gem,
    ]
}

pub fn get(id: &str) -> Option<&'static dyn Manager> {
    all().iter().copied().find(|m| m.meta().id == id)
}

/// Managers that can exist on this OS.
pub fn for_this_os() -> Vec<&'static dyn Manager> {
    let os = crate::platform::current().os;
    all().iter().copied().filter(|m| m.meta().platforms.contains(&os)).collect()
}

/// Which project-level managers a folder uses, from the files in it.
pub fn detect_project(dir: &std::path::Path) -> Vec<&'static str> {
    let os = crate::platform::current().os;
    let has = |f: &str| dir.join(f).exists();
    let mut found: Vec<&'static str> = vec![];
    for m in all() {
        let meta = m.meta();
        if !meta.project || !meta.platforms.contains(&os) {
            continue;
        }
        if meta.markers.iter().any(|f| has(f)) {
            found.push(meta.id);
        }
    }
    // One JavaScript manager per project: the lockfile says which.
    if found.contains(&"pnpm") || found.contains(&"yarn") {
        found.retain(|m| *m != "npm");
    }
    // pyproject.toml marks Poetry only when it has a [tool.poetry] table, and uv only with uv.lock.
    if found.contains(&"poetry") {
        let py = std::fs::read_to_string(dir.join("pyproject.toml")).unwrap_or_default();
        if !py.contains("[tool.poetry") && !has("poetry.lock") {
            found.retain(|m| *m != "poetry");
        }
    }
    if found.contains(&"uv") || found.contains(&"poetry") {
        found.retain(|m| *m != "pip" || has(".venv") || has("venv"));
    }
    found
}

pub const MAC: &[Os] = &[Os::Macos];
pub const LINUX: &[Os] = &[Os::Linux];
pub const WIN: &[Os] = &[Os::Windows];
pub const DESKTOP: &[Os] = &[Os::Macos, Os::Windows, Os::Linux];
pub const MAC_LINUX: &[Os] = &[Os::Macos, Os::Linux];

/// Never part of "update everything": a new release of the whole system is its own decision.
pub fn on_its_own(id: &str) -> bool {
    id == "ubuntu"
}
