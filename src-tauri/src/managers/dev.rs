//! Language package managers. Each works system-wide (global installs, tool installs) and,
//! where it makes sense, inside a project folder.

use super::*;
use crate::exec::capture;
use anyhow::{anyhow, bail};
use futures_util::{stream, StreamExt};
use serde_json::Value;
use std::path::Path;

fn json(text: &str) -> Result<Value> {
    // Some tools print warnings before the JSON.
    let start = text.find(['{', '[']).ok_or_else(|| anyhow!("No JSON in the output"))?;
    Ok(serde_json::from_str(&text[start..])?)
}

/// Look up the newest version of each package in a registry, a few at a time.
async fn latest_from<F, Fut>(pkgs: Vec<Package>, lookup: F) -> Vec<Package>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Option<String>>,
{
    let lookup = &lookup;
    stream::iter(pkgs)
        .map(|p| async move {
            let latest = lookup(p.id.clone()).await;
            Package { latest, ..p }
        })
        .buffer_unordered(8)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .filter(|p| match (&p.version, &p.latest) {
            (Some(v), Some(l)) => crate::version::is_newer(l, v),
            _ => false,
        })
        .collect()
}

async fn http_json(url: String) -> Option<Value> {
    crate::sources::client().get(url).send().await.ok()?.error_for_status().ok()?.json().await.ok()
}

async fn pypi_latest(name: String) -> Option<String> {
    http_json(format!("https://pypi.org/pypi/{name}/json")).await?["info"]["version"].as_str().map(Into::into)
}

async fn npm_latest(name: String) -> Option<String> {
    http_json(format!("https://registry.npmjs.org/{name}/latest")).await?["version"].as_str().map(Into::into)
}

async fn crates_latest(name: String) -> Option<String> {
    let v = http_json(format!("https://crates.io/api/v1/crates/{name}")).await?;
    v["crate"]["max_stable_version"].as_str().or(v["crate"]["max_version"].as_str()).map(Into::into)
}

/// PyPI has no search API; an exact name lookup is the reliable answer.
async fn pypi_search(q: &str) -> Result<Vec<Package>> {
    let name = q.trim().replace(' ', "-");
    match http_json(format!("https://pypi.org/pypi/{name}/json")).await {
        Some(v) => Ok(vec![Package {
            latest: v["info"]["version"].as_str().map(Into::into),
            description: v["info"]["summary"].as_str().map(Into::into),
            ..Package::new(v["info"]["name"].as_str().unwrap_or(&name), None)
        }]),
        None => bail!("No PyPI package is called \"{name}\" (PyPI only finds exact names)"),
    }
}

async fn npm_search(q: &str) -> Result<Vec<Package>> {
    let url = format!(
        "https://registry.npmjs.org/-/v1/search?size=40&text={}",
        url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>()
    );
    let v = http_json(url).await.ok_or_else(|| anyhow!("Couldn't reach the npm registry"))?;
    Ok(v["objects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let p = &o["package"];
            Some(Package {
                latest: p["version"].as_str().map(Into::into),
                description: p["description"].as_str().map(Into::into),
                ..Package::new(p["name"].as_str()?, None)
            })
        })
        .collect())
}

fn read_package_json(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

fn dev_deps(dir: Option<&PathBuf>) -> std::collections::HashSet<String> {
    dir.map(|d| read_package_json(d)["devDependencies"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default())
        .unwrap_or_default()
}

// ── npm ─────────────────────────────────────────────────────────────────────────────

pub struct Npm;

static NPM: Meta = Meta {
    id: "npm",
    name: "npm",
    program: "npm",
    platforms: DESKTOP,
    project: true,
    global: true,
    markers: &["package-lock.json", "package.json"],
    homepage: "https://www.npmjs.com",
    blurb: "Node.js packages",
    refresh: false,
    system: false,
    search: true,
};

pub fn parse_npm_ls(text: &str, dev: &std::collections::HashSet<String>) -> Result<Vec<Package>> {
    let v = json(text)?;
    Ok(v["dependencies"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, d)| Package {
                    kind: dev.contains(k).then(|| "dev".to_string()),
                    ..Package::new(k, d["version"].as_str().map(Into::into))
                })
                .collect()
        })
        .unwrap_or_default())
}

/// `npm outdated --json` and `pnpm outdated --format json`: {name: {current, latest}}.
pub fn parse_outdated_map(text: &str) -> Result<Vec<Package>> {
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    let v = json(text)?;
    Ok(v.as_object()
        .map(|o| {
            o.iter()
                .map(|(k, d)| {
                    let d = if d.is_array() { &d[0] } else { d };
                    Package {
                        latest: d["latest"].as_str().map(Into::into),
                        ..Package::new(k, d["current"].as_str().map(Into::into))
                    }
                })
                .collect()
        })
        .unwrap_or_default())
}

fn g(s: &Scope) -> bool {
    s.global()
}

/// A project dev dependency (pls install --dev).
fn dev(s: &Scope, p: &Package) -> bool {
    !s.global() && p.kind.as_deref() == Some("dev")
}

#[async_trait]
impl Manager for Npm {
    fn meta(&self) -> &'static Meta {
        &NPM
    }
    async fn list(&self, s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("npm", &["ls", "--depth=0", "--json"]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref())).await?;
        parse_npm_ls(&out.stdout, &dev_deps(s.dir.as_ref()))
    }
    async fn outdated(&self, s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("npm", &["outdated", "--json"]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref())).await?;
        parse_outdated_map(&out.stdout)
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        npm_search(q).await
    }
    fn install(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("npm", &["install", &p.id]).args_if(dev(s, p), &["--save-dev"]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref()))
    }
    fn install_version(&self, s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        Ok(Cmd::new("npm", &["install", &format!("{}@{v}", p.id)]).args_if(dev(s, p), &["--save-dev"]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref()))
    }
    fn uninstall(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("npm", &["uninstall", &p.id]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref()))
    }
    fn upgrade(&self, s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => Cmd::new("npm", &["install", &format!("{}@latest", p.id)])
                .args_if(p.kind.as_deref() == Some("dev"), &["--save-dev"]),
            None => Cmd::new("npm", &["update"]),
        }
        .args_if(g(s), &["-g"])
        .cwd(s.dir.as_ref()))
    }
}

// ── pnpm ────────────────────────────────────────────────────────────────────────────

pub struct Pnpm;

static PNPM: Meta = Meta {
    id: "pnpm",
    name: "pnpm",
    program: "pnpm",
    platforms: DESKTOP,
    project: true,
    global: true,
    markers: &["pnpm-lock.yaml", "pnpm-workspace.yaml"],
    homepage: "https://pnpm.io",
    blurb: "Fast, disk-efficient Node.js packages",
    refresh: false,
    system: false,
    search: true,
};

#[async_trait]
impl Manager for Pnpm {
    fn meta(&self) -> &'static Meta {
        &PNPM
    }
    async fn list(&self, s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("pnpm", &["ls", "--depth=0", "--json"]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref()))
            .await?
            .stdout_or_err()?;
        let v = json(&out)?;
        let mut pkgs = vec![];
        for proj in v.as_array().into_iter().flatten() {
            for (key, kind) in [("dependencies", None), ("devDependencies", Some("dev")), ("optionalDependencies", None)] {
                for (k, d) in proj[key].as_object().into_iter().flatten() {
                    pkgs.push(Package {
                        kind: kind.map(Into::into),
                        ..Package::new(k, d["version"].as_str().map(Into::into))
                    });
                }
            }
        }
        Ok(pkgs)
    }
    async fn outdated(&self, s: &Scope) -> Result<Vec<Package>> {
        let out =
            capture(&Cmd::new("pnpm", &["outdated", "--format", "json"]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref())).await?;
        parse_outdated_map(&out.stdout)
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        npm_search(q).await
    }
    fn install(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("pnpm", &["add", &p.id]).args_if(dev(s, p), &["-D"]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref()))
    }
    fn install_version(&self, s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        Ok(Cmd::new("pnpm", &["add", &format!("{}@{v}", p.id)]).args_if(dev(s, p), &["-D"]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref()))
    }
    fn uninstall(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("pnpm", &["remove", &p.id]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref()))
    }
    fn upgrade(&self, s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        let mut c = Cmd::new("pnpm", &["update", "--latest"]).args_if(g(s), &["-g"]).cwd(s.dir.as_ref());
        if let Some(p) = p {
            c = c.arg(p.id.clone());
        }
        Ok(c)
    }
}

// ── Yarn (projects) ─────────────────────────────────────────────────────────────────

pub struct Yarn;

static YARN: Meta = Meta {
    id: "yarn",
    name: "Yarn",
    program: "yarn",
    platforms: DESKTOP,
    project: true,
    global: false,
    markers: &["yarn.lock", ".yarnrc.yml"],
    homepage: "https://yarnpkg.com",
    blurb: "Node.js packages, per project",
    refresh: false,
    system: false,
    search: true,
};

fn yarn_classic(dir: Option<&PathBuf>) -> bool {
    !dir.is_some_and(|d| d.join(".yarnrc.yml").exists())
}

/// Dependencies from package.json, with the installed version from node_modules.
fn project_node_deps(dir: &Path) -> Vec<Package> {
    let pj = read_package_json(dir);
    let mut out = vec![];
    for (key, kind) in [("dependencies", None), ("devDependencies", Some("dev"))] {
        for (name, range) in pj[key].as_object().into_iter().flatten() {
            let installed = std::fs::read_to_string(dir.join("node_modules").join(name).join("package.json"))
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .and_then(|v| v["version"].as_str().map(String::from));
            out.push(Package {
                kind: kind.map(Into::into),
                description: installed.is_none().then(|| format!("wants {}", range.as_str().unwrap_or("?"))),
                ..Package::new(name, installed)
            });
        }
    }
    out
}

#[async_trait]
impl Manager for Yarn {
    fn meta(&self) -> &'static Meta {
        &YARN
    }
    async fn list(&self, s: &Scope) -> Result<Vec<Package>> {
        let dir = s.dir.as_ref().ok_or_else(|| anyhow!("Yarn works per project: add a folder"))?;
        Ok(project_node_deps(dir))
    }
    async fn outdated(&self, s: &Scope) -> Result<Vec<Package>> {
        let pkgs = self.list(s).await?;
        Ok(latest_from(pkgs, npm_latest).await)
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        npm_search(q).await
    }
    fn install(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("yarn", &["add", &p.id]).args_if(dev(s, p), &["--dev"]).cwd(s.dir.as_ref()))
    }
    fn install_version(&self, s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        Ok(Cmd::new("yarn", &["add", &format!("{}@{v}", p.id)]).args_if(dev(s, p), &["--dev"]).cwd(s.dir.as_ref()))
    }
    fn uninstall(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("yarn", &["remove", &p.id]).cwd(s.dir.as_ref()))
    }
    fn upgrade(&self, s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        let classic = yarn_classic(s.dir.as_ref());
        Ok(match (p, classic) {
            (Some(p), true) => Cmd::new("yarn", &["upgrade", &p.id, "--latest"]),
            (Some(p), false) => Cmd::new("yarn", &["up", &format!("{}@latest", p.id)]),
            (None, true) => Cmd::new("yarn", &["upgrade", "--latest"]),
            (None, false) => Cmd::new("yarn", &["up", "*"]),
        }
        .cwd(s.dir.as_ref()))
    }
    fn check_project(&self, dir: &PathBuf) -> Result<()> {
        if !dir.join("package.json").exists() {
            bail!("There's no package.json in {}", dir.display());
        }
        Ok(())
    }
}

// ── pip ─────────────────────────────────────────────────────────────────────────────

pub struct Pip;

static PIP: Meta = Meta {
    id: "pip",
    name: "pip",
    program: if cfg!(windows) { "python" } else { "python3" },
    platforms: DESKTOP,
    project: true,
    global: true,
    markers: &["requirements.txt", ".venv", "venv"],
    homepage: "https://pypi.org",
    blurb: "Python packages, system or virtualenv",
    refresh: false,
    system: false,
    search: true,
};

/// "pip 24.0 from /…/site-packages/pip (python 3.13)" → "pip 24.0 · Python 3.13".
pub fn pip_version(text: &str) -> String {
    let t = text.trim();
    let pip = t.split(" from ").next().unwrap_or(t).trim();
    match t.rsplit_once("(python ") {
        Some((_, py)) => format!("{pip} · Python {}", py.trim_end_matches(')').trim()),
        None => pip.to_string(),
    }
}

/// The Python to run: the project's virtualenv, or the system one.
pub fn python_for(scope: &Scope) -> Result<String> {
    let Some(dir) = &scope.dir else {
        return Ok(PIP.program.into());
    };
    let bin = if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" };
    for env in [".venv", "venv", "env", ".env"] {
        let p = dir.join(env).join(bin);
        if p.exists() {
            return Ok(p.to_string_lossy().into());
        }
    }
    bail!("No virtualenv in {} (looked for .venv, venv and env)", dir.display())
}

pub(super) fn pip(scope: &Scope, args: &[&str]) -> Result<Cmd> {
    let py = python_for(scope)?;
    Ok(Cmd::new(&py, &["-m", "pip"]).args_if(true, args).cwd(scope.dir.as_ref()))
}

/// pip outside any project.
pub(crate) fn pip_global(args: &[&str]) -> Result<Cmd> {
    pip(&Scope::default(), args)
}

pub fn parse_pip_json(text: &str) -> Result<Vec<Package>> {
    let v = json(text)?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some(Package {
                latest: p["latest_version"].as_str().map(Into::into),
                ..Package::new(p["name"].as_str()?, p["version"].as_str().map(Into::into))
            })
        })
        .collect())
}

#[async_trait]
impl Manager for Pip {
    fn meta(&self) -> &'static Meta {
        &PIP
    }
    async fn version(&self) -> Option<String> {
        let out = capture(&pip(&Scope::default(), &["--version"]).ok()?).await.ok()?;
        out.ok().then(|| pip_version(&out.stdout))
    }
    async fn list(&self, s: &Scope) -> Result<Vec<Package>> {
        parse_pip_json(&capture(&pip(s, &["list", "--format=json", "--not-required"])?).await?.stdout_or_err()?)
    }
    async fn outdated(&self, s: &Scope) -> Result<Vec<Package>> {
        parse_pip_json(&capture(&pip(s, &["list", "--outdated", "--format=json"])?).await?.stdout_or_err()?)
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        pypi_search(q).await
    }
    async fn chosen(&self, s: &Scope) -> Result<Vec<Package>> {
        // Only what no other package needs, and not pip's own tools.
        let out = capture(&pip(s, &["list", "--not-required", "--format=json"])?).await?.stdout_or_err()?;
        Ok(parse_pip_json(&out)?.into_iter().filter(|p| !["pip", "setuptools", "wheel"].contains(&p.id.as_str())).collect())
    }
    fn install(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        pip(s, &["install", &p.id])
    }
    fn install_version(&self, s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        pip(s, &["install", &format!("{}=={v}", p.id)])
    }
    fn uninstall(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        pip(s, &["uninstall", "-y", &p.id])
    }
    fn upgrade(&self, s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        match p {
            Some(p) => pip(s, &["install", "--upgrade", &p.id]),
            None => bail!("pip can't upgrade everything at once: upgrade packages one by one"),
        }
    }
    fn check_project(&self, dir: &PathBuf) -> Result<()> {
        python_for(&Scope { dir: Some(dir.clone()) }).map(|_| ())
    }
}

// ── pipx ────────────────────────────────────────────────────────────────────────────

pub struct Pipx;

static PIPX: Meta = Meta {
    id: "pipx",
    name: "pipx",
    program: "pipx",
    platforms: DESKTOP,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://pipx.pypa.io",
    blurb: "Python apps in their own environments",
    refresh: false,
    system: false,
    search: true,
};

#[async_trait]
impl Manager for Pipx {
    fn meta(&self) -> &'static Meta {
        &PIPX
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        let v = json(&capture(&Cmd::new("pipx", &["list", "--json"])).await?.stdout_or_err()?)?;
        Ok(v["venvs"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, venv)| {
                let main = &venv["metadata"]["main_package"];
                Package::new(
                    main["package"].as_str().unwrap_or(name),
                    main["package_version"].as_str().map(Into::into),
                )
            })
            .collect())
    }
    async fn outdated(&self, s: &Scope) -> Result<Vec<Package>> {
        Ok(latest_from(self.list(s).await?, pypi_latest).await)
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        pypi_search(q).await
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("pipx", &["install", &p.id]))
    }
    fn install_version(&self, _s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        Ok(Cmd::new("pipx", &["install", "--force", &format!("{}=={v}", p.id)]))
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("pipx", &["uninstall", &p.id]))
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => Cmd::new("pipx", &["upgrade", &p.id]),
            None => Cmd::new("pipx", &["upgrade-all"]),
        })
    }
}

// ── Poetry (projects) ───────────────────────────────────────────────────────────────

pub struct Poetry;

static POETRY: Meta = Meta {
    id: "poetry",
    name: "Poetry",
    program: "poetry",
    platforms: DESKTOP,
    project: true,
    global: false,
    markers: &["poetry.lock", "pyproject.toml"],
    homepage: "https://python-poetry.org",
    blurb: "Python projects and their lockfiles",
    refresh: false,
    system: false,
    search: true,
};

/// `poetry show`: "name (!) 1.2.3 description"; with --outdated: "name 1.2.3 1.3.0 description".
pub fn parse_poetry(text: &str, outdated: bool) -> Vec<Package> {
    text.lines()
        .filter_map(|l| {
            let mut f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 2 {
                return None;
            }
            let missing = f[1] == "(!)";
            if missing {
                f.remove(1);
            }
            let name = f[0];
            let version = f.get(1).map(|s| s.to_string());
            let (latest, rest) = if outdated { (f.get(2).map(|s| s.to_string()), 3) } else { (None, 2) };
            let desc = f.get(rest..).map(|d| d.join(" ")).filter(|d| !d.is_empty());
            Some(Package {
                latest,
                description: if missing { Some("not installed in the environment".into()) } else { desc },
                ..Package::new(name, version)
            })
        })
        .collect()
}

#[async_trait]
impl Manager for Poetry {
    fn meta(&self) -> &'static Meta {
        &POETRY
    }
    async fn list(&self, s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("poetry", &["show", "--top-level", "--no-ansi"]).cwd(s.dir.as_ref())).await?;
        Ok(parse_poetry(&out.stdout_or_err()?, false))
    }
    async fn outdated(&self, s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("poetry", &["show", "--outdated", "--top-level", "--no-ansi"]).cwd(s.dir.as_ref())).await?;
        Ok(parse_poetry(&out.stdout_or_err()?, true))
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        pypi_search(q).await
    }
    fn install(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("poetry", &["add", &p.id]).args_if(dev(s, p), &["--group", "dev"]).cwd(s.dir.as_ref()))
    }
    fn install_version(&self, s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        Ok(Cmd::new("poetry", &["add", &format!("{}@{v}", p.id)]).args_if(dev(s, p), &["--group", "dev"]).cwd(s.dir.as_ref()))
    }
    fn uninstall(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("poetry", &["remove", &p.id]).cwd(s.dir.as_ref()))
    }
    fn upgrade(&self, s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            // `add name@latest` moves the constraint too; `update` stays inside it.
            Some(p) => Cmd::new("poetry", &["add", &format!("{}@latest", p.id)]),
            None => Cmd::new("poetry", &["update"]),
        }
        .cwd(s.dir.as_ref()))
    }
    fn check_project(&self, dir: &PathBuf) -> Result<()> {
        if !dir.join("pyproject.toml").exists() {
            bail!("There's no pyproject.toml in {}", dir.display());
        }
        Ok(())
    }
}

// ── uv ──────────────────────────────────────────────────────────────────────────────

pub struct Uv;

static UV: Meta = Meta {
    id: "uv",
    name: "uv",
    program: "uv",
    platforms: DESKTOP,
    project: true,
    global: true,
    markers: &["uv.lock"],
    homepage: "https://docs.astral.sh/uv/",
    blurb: "Python tools and projects",
    refresh: false,
    system: false,
    search: true,
};

/// `uv tool list`: "ruff v0.4.1" followed by "- ruff" lines for its commands.
pub fn parse_uv_tools(text: &str) -> Vec<Package> {
    text.lines()
        .filter(|l| !l.starts_with('-') && !l.starts_with(' ') && !l.trim().is_empty())
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let name = f.next()?;
            let ver = f.next().map(|v| v.trim_start_matches('v').to_string());
            Some(Package::new(name, ver))
        })
        .collect()
}

#[async_trait]
impl Manager for Uv {
    fn meta(&self) -> &'static Meta {
        &UV
    }
    async fn list(&self, s: &Scope) -> Result<Vec<Package>> {
        match &s.dir {
            None => Ok(parse_uv_tools(&capture(&Cmd::new("uv", &["tool", "list"])).await?.stdout_or_err()?)),
            Some(d) => parse_pip_json(
                &capture(&Cmd::new("uv", &["pip", "list", "--format", "json"]).cwd(Some(d))).await?.stdout_or_err()?,
            ),
        }
    }
    async fn outdated(&self, s: &Scope) -> Result<Vec<Package>> {
        match &s.dir {
            None => Ok(latest_from(self.list(s).await?, pypi_latest).await),
            Some(d) => parse_pip_json(
                &capture(&Cmd::new("uv", &["pip", "list", "--outdated", "--format", "json"]).cwd(Some(d)))
                    .await?
                    .stdout_or_err()?,
            ),
        }
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        pypi_search(q).await
    }
    fn install(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(match &s.dir {
            None => Cmd::new("uv", &["tool", "install", &p.id]),
            Some(d) => Cmd::new("uv", &["add", &p.id]).args_if(dev(s, p), &["--dev"]).cwd(Some(d)),
        })
    }
    fn install_version(&self, s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        let exact = format!("{}=={v}", p.id);
        Ok(match &s.dir {
            None => Cmd::new("uv", &["tool", "install", "--force", &exact]),
            Some(d) => Cmd::new("uv", &["add", &exact]).args_if(dev(s, p), &["--dev"]).cwd(Some(d)),
        })
    }
    fn uninstall(&self, s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(match &s.dir {
            None => Cmd::new("uv", &["tool", "uninstall", &p.id]),
            Some(d) => Cmd::new("uv", &["remove", &p.id]).cwd(Some(d)),
        })
    }
    fn upgrade(&self, s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match (&s.dir, p) {
            (None, Some(p)) => Cmd::new("uv", &["tool", "upgrade", &p.id]),
            (None, None) => Cmd::new("uv", &["tool", "upgrade", "--all"]),
            (Some(d), Some(p)) => Cmd::new("uv", &["sync", "--upgrade-package", &p.id]).cwd(Some(d)),
            (Some(d), None) => Cmd::new("uv", &["sync", "--upgrade"]).cwd(Some(d)),
        })
    }
}

// ── Cargo ───────────────────────────────────────────────────────────────────────────

pub struct Cargo;

static CARGO: Meta = Meta {
    id: "cargo",
    name: "Cargo",
    program: "cargo",
    platforms: DESKTOP,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://crates.io",
    blurb: "Rust binaries from crates.io",
    refresh: false,
    system: false,
    search: true,
};

/// `cargo install --list`: "ripgrep v14.1.0:" then indented binary names.
pub fn parse_cargo_list(text: &str) -> Vec<Package> {
    text.lines()
        .filter(|l| !l.starts_with(' ') && l.ends_with(':'))
        .filter_map(|l| {
            let mut f = l.trim_end_matches(':').split_whitespace();
            let name = f.next()?;
            let ver = f.next().map(|v| v.trim_start_matches('v').to_string());
            // Installs from git or a path say so in parentheses: they have no crates.io version.
            let local = l.contains('(');
            Some(Package { kind: local.then(|| "local".into()), ..Package::new(name, ver) })
        })
        .collect()
}

/// How `cargo install` installed a crate, from `~/.cargo/.crates2.json`: its features,
/// profile and source, so an update installs it the same way (and the programs it put there).
#[derive(Debug, Default, PartialEq)]
pub struct CargoInstall {
    pub args: Vec<String>,
    pub bins: Vec<String>,
}

fn cargo_home() -> Option<PathBuf> {
    std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| dirs::home_dir().map(|h| h.join(".cargo")))
}

pub fn cargo_recorded(json: &str, name: &str) -> Option<CargoInstall> {
    let v: Value = serde_json::from_str(json).ok()?;
    let (key, e) = v["installs"].as_object()?.iter().find(|(k, _)| k.split_whitespace().next() == Some(name))?;
    let mut args = vec![];
    // "name 1.2.3 (git+https://github.com/a/b#abc123)" or "(path+file:///…)": install from there again.
    if let Some(src) = key.rsplit_once('(').map(|x| x.1.trim_end_matches(')')) {
        if let Some(git) = src.strip_prefix("git+") {
            let url = git.split(['#', '?']).next().unwrap_or(git);
            args.extend(["--git".into(), url.to_string()]);
        } else if let Some(path) = src.strip_prefix("path+file://") {
            args.extend(["--path".into(), path.to_string()]);
        }
    }
    let features: Vec<&str> = e["features"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    if !features.is_empty() {
        args.extend(["--features".into(), features.join(",")]);
    }
    if e["all_features"].as_bool() == Some(true) {
        args.push("--all-features".into());
    }
    if e["no_default_features"].as_bool() == Some(true) {
        args.push("--no-default-features".into());
    }
    match e["profile"].as_str() {
        Some("dev") => args.push("--debug".into()),
        Some(p) if p != "release" => args.extend(["--profile".into(), p.to_string()]),
        _ => {}
    }
    let bins = e["bins"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    Some(CargoInstall { args, bins })
}

fn cargo_install_of(name: &str) -> Option<CargoInstall> {
    let json = std::fs::read_to_string(cargo_home()?.join(".crates2.json")).ok()?;
    cargo_recorded(&json, name)
}

/// cargo's "Consider enabling some of the needed features by passing, e.g., `--features="cli"`":
/// the features it names.
pub fn cargo_suggested_features(output: &[String]) -> Option<String> {
    let line = output.iter().find(|l| l.contains("Consider enabling") && l.contains("--features"))?;
    let after = &line[line.find("--features")? + "--features".len()..];
    let f: String = after.trim_start_matches(['=', ' ']).trim_start_matches(['"', '\'']).chars().take_while(|c| !matches!(c, '"' | '\'' | '`' | ' ')).collect();
    (!f.is_empty()).then_some(f)
}

#[async_trait]
impl Manager for Cargo {
    fn meta(&self) -> &'static Meta {
        &CARGO
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        Ok(parse_cargo_list(&capture(&Cmd::new("cargo", &["install", "--list"])).await?.stdout_or_err()?))
    }
    async fn outdated(&self, s: &Scope) -> Result<Vec<Package>> {
        let pkgs = self.list(s).await?.into_iter().filter(|p| p.kind.is_none()).collect();
        Ok(latest_from(pkgs, crates_latest).await)
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let url = format!(
            "https://crates.io/api/v1/crates?per_page=40&q={}",
            url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>()
        );
        let v = http_json(url).await.ok_or_else(|| anyhow!("Couldn't reach crates.io"))?;
        Ok(v["crates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                Some(Package {
                    latest: c["max_stable_version"].as_str().or(c["max_version"].as_str()).map(Into::into),
                    description: c["description"].as_str().map(|d| d.trim().to_string()),
                    ..Package::new(c["name"].as_str()?, None)
                })
            })
            .collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("cargo", &["install", "--locked", &p.id]))
    }
    fn install_version(&self, _s: &Scope, p: &Package, v: &str) -> Result<Cmd> {
        Ok(Cmd::new("cargo", &["install", "--locked", "--force", "--version", v, &p.id]))
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("cargo", &["uninstall", &p.id]))
    }
    fn retry(&self, cmd: &Cmd, output: &[String]) -> Option<(Cmd, String)> {
        if cmd.args.first().map(String::as_str) != Some("install") {
            return None;
        }
        let want = cargo_suggested_features(output)?;
        let mut next = cmd.clone();
        // Add to the features it already had, if any.
        match next.args.iter().position(|a| a == "--features") {
            Some(i) if i + 1 < next.args.len() => {
                let have = next.args[i + 1].clone();
                let mut all: Vec<&str> = have.split(',').collect();
                for f in want.split(',') {
                    if !all.contains(&f) {
                        all.push(f);
                    }
                }
                if all.len() == have.split(',').count() {
                    return None; // Already asked for these: don't loop.
                }
                next.args[i + 1] = all.join(",");
            }
            _ => {
                let at = next.args.len().saturating_sub(1);
                next.args.insert(at, want.clone());
                next.args.insert(at, "--features".into());
            }
        }
        Some((next, format!("Cargo installed no programs: it needs the feature{} {want}. Trying again with them.", if want.contains(',') { "s" } else { "" })))
    }
    fn reads_output(&self) -> bool {
        true
    }
    async fn after_change(&self, _s: &Scope, p: &Package) -> Option<String> {
        let rec = cargo_install_of(&p.id)?;
        if rec.bins.is_empty() {
            return Some(format!("{} installed, but with no programs: it may need --features", p.id));
        }
        let bin = cargo_home()?.join("bin");
        let missing: Vec<&String> = rec.bins.iter().filter(|b| !bin.join(b).exists() && !bin.join(format!("{b}.exe")).exists()).collect();
        (!missing.is_empty()).then(|| format!("{} is recorded as installed, but {} {} missing from {}", p.id, missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "), if missing.len() == 1 { "is" } else { "are" }, bin.display()))
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        match p {
            // `cargo install` replaces an older install with the newest version, installed
            // the way it was the first time (its features, profile and source).
            Some(p) => {
                let mut c = Cmd::new("cargo", &["install", "--locked"]);
                for a in cargo_install_of(&p.id).map(|r| r.args).unwrap_or_default() {
                    c = c.arg(a);
                }
                Ok(c.arg(p.id.clone()))
            }
            None if crate::platform::find_program("cargo-install-update").is_some() => {
                Ok(Cmd::new("cargo", &["install-update", "-a"]))
            }
            None => bail!("Upgrading every crate at once needs cargo-update (cargo install cargo-update)"),
        }
    }
}

// ── RubyGems ────────────────────────────────────────────────────────────────────────

pub struct Gem;

static GEM: Meta = Meta {
    id: "gem",
    name: "RubyGems",
    program: "gem",
    platforms: DESKTOP,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://rubygems.org",
    blurb: "Ruby gems",
    refresh: false,
    system: false,
    search: true,
};

/// "rake (13.1.0, default: 13.0.6)" or, from `gem outdated`, "rake (13.0.6 < 13.1.0)".
pub fn parse_gem(text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|l| {
            let (name, rest) = l.trim().split_once(" (")?;
            let inner = rest.trim_end_matches(')');
            if let Some((a, b)) = inner.split_once(" < ") {
                return Some(Package { latest: Some(b.trim().into()), ..Package::new(name, Some(a.trim().into())) });
            }
            let first = inner.split(',').next()?.trim().trim_start_matches("default: ");
            Some(Package::new(name, Some(first.into())))
        })
        .collect()
}

/// The gem Pakyard runs is macOS's own (/usr/bin/gem, Ruby in /System).
fn system_ruby() -> bool {
    cfg!(target_os = "macos") && crate::platform::find_program("gem").is_some_and(|p| p.starts_with("/usr/bin") || p.starts_with("/System"))
}

/// "RUBY VERSION: 2.6.10 (2022-04-12 patchlevel 210) [universal.arm64e-darwin25]" in
/// `gem environment`: the Ruby that this gem runs on.
pub fn gem_ruby_version(env: &str) -> Option<String> {
    let l = env.lines().find(|l| l.trim_start().trim_start_matches("- ").starts_with("RUBY VERSION:"))?;
    Some(l.split_once(':')?.1.split_whitespace().next()?.to_string())
}

/// Does `ruby` meet a gem's Ruby requirement (">= 3.2", "~> 2.7", ">= 2.5, < 4")?
pub fn ruby_meets(req: &str, ruby: &str) -> bool {
    use crate::version::compare;
    use std::cmp::Ordering::*;
    req.split(',').all(|part| {
        let part = part.trim();
        let (op, v) = match part.find(|c: char| c.is_ascii_digit()) {
            Some(i) => (part[..i].trim(), part[i..].trim()),
            None => return true,
        };
        let c = compare(ruby, v);
        match op {
            ">=" => c != Less,
            ">" => c == Greater,
            "<=" => c != Greater,
            "<" => c == Less,
            "!=" => c != Equal,
            // "~> 2.7" is at least 2.7 and below 3; "~> 2.7.1" below 2.8.
            "~>" => {
                let mut nums: Vec<u64> = v.split('.').filter_map(|x| x.parse().ok()).collect();
                if nums.len() > 1 {
                    nums.pop();
                }
                if let Some(last) = nums.last_mut() {
                    *last += 1;
                }
                let below = nums.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(".");
                c != Less && compare(ruby, &below) == Less
            }
            _ => c == Equal, // "=" or a bare version
        }
    })
}

/// The newest release of a gem that runs on `ruby`, from rubygems.org's list of its versions
/// (newest first). None when the list says nothing usable.
pub fn newest_for_ruby(versions_json: &str, ruby: &str) -> Option<String> {
    let list: Vec<Value> = serde_json::from_str(versions_json).ok()?;
    let mut best: Option<String> = None;
    for v in &list {
        if v["prerelease"].as_bool() == Some(true) {
            continue;
        }
        let Some(n) = v["number"].as_str() else { continue };
        if !ruby_meets(v["ruby_version"].as_str().unwrap_or(">= 0"), ruby) {
            continue;
        }
        if best.as_deref().is_none_or(|b| crate::version::compare(n, b).is_gt()) {
            best = Some(n.to_string());
        }
    }
    best
}

/// `gem outdated` offers the newest release even when it needs a newer Ruby (macOS's own is
/// 2.6), and `gem update` then fails while saying it updated. Offer the newest release that
/// runs on this Ruby instead, and leave out gems that are already on it.
async fn gem_for_this_ruby(list: Vec<Package>) -> Vec<Package> {
    let Some(ruby) = capture(&Cmd::new("gem", &["environment"])).await.ok().and_then(|o| gem_ruby_version(&o.stdout)) else {
        return list;
    };
    let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).user_agent("Pakyard").build();
    let Ok(http) = http else { return list };
    let checked: Vec<Option<Package>> = stream::iter(list)
        .map(|mut p| {
            let http = http.clone();
            let ruby = ruby.clone();
            async move {
                let url = format!("https://rubygems.org/api/v1/versions/{}.json", p.id);
                let text = match http.get(&url).send().await {
                    Ok(r) if r.status().is_success() => r.text().await.ok(),
                    _ => None,
                };
                // Not on rubygems.org (another source), or offline: leave it as gem said.
                let Some(best) = text.and_then(|t| newest_for_ruby(&t, &ruby)) else { return Some(p) };
                let have = p.version.clone().unwrap_or_default();
                if crate::version::compare(&best, &have).is_le() {
                    return None; // the newer ones all need a newer Ruby
                }
                if let Some(latest) = &p.latest {
                    if latest != &best {
                        p.description = Some(format!("{latest} needs a newer Ruby than {ruby}: {best} is the newest for it"));
                    }
                }
                p.latest = Some(best);
                Some(p)
            }
        })
        .buffered(8)
        .collect()
        .await;
    checked.into_iter().flatten().collect()
}

#[async_trait]
impl Manager for Gem {
    fn meta(&self) -> &'static Meta {
        &GEM
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        Ok(parse_gem(&capture(&Cmd::new("gem", &["list", "--local"])).await?.stdout_or_err()?))
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        Ok(gem_for_this_ruby(parse_gem(&capture(&Cmd::new("gem", &["outdated"])).await?.stdout)).await)
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("gem", &["search", q])).await?;
        Ok(parse_gem(&out.stdout).into_iter().map(|p| Package { latest: p.version, version: None, ..p }).collect())
    }
    // macOS's own Ruby keeps its gems in /Library/Ruby, which needs admin rights (and
    // belongs to the system): changes go to your home folder instead (~/.gem).
    async fn chosen(&self, _s: &Scope) -> Result<Vec<Package>> {
        // The ones that come with Ruby are there already.
        let out = capture(&Cmd::new("gem", &["list", "--local"])).await?.stdout_or_err()?;
        let own: String = out.lines().filter(|l| !l.contains("(default: ")).collect::<Vec<_>>().join("\n");
        Ok(parse_gem(&own))
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("gem", &["install"]).args_if(system_ruby(), &["--user-install"]).arg(p.id.clone()))
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("gem", &["uninstall", "-x", "-a"]).args_if(system_ruby(), &["--user-install"]).arg(p.id.clone()))
    }
    // `gem update` picks the newest release whatever Ruby it needs, then says it updated even
    // when it couldn't: install the version the Updates list offers, one gem at a time.
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        let Some(p) = p else { bail!("gems update one at a time, to a version this Ruby can run") };
        let c = Cmd::new("gem", &["install"]).args_if(system_ruby(), &["--user-install"]).arg(p.id.clone());
        Ok(match &p.latest {
            Some(v) => c.arg("-v").arg(v.clone()),
            None => Cmd::new("gem", &["update"]).args_if(system_ruby(), &["--user-install"]).arg(p.id.clone()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gem_picks_a_version_this_ruby_runs() {
        assert_eq!(gem_ruby_version("RubyGems Environment:\n  - RUBYGEMS VERSION: 3.0.3.1\n  - RUBY VERSION: 2.6.10 (2022-04-12 patchlevel 210) [universal.arm64e-darwin25]\n").as_deref(), Some("2.6.10"));
        assert!(ruby_meets(">= 2.5, < 4", "2.6.10"));
        assert!(!ruby_meets(">= 3.2", "2.6.10"));
        assert!(ruby_meets("~> 2.6", "2.7.1") && !ruby_meets("~> 2.6", "3.0"));
        assert!(!ruby_meets("~> 2.6.3", "2.7.0"));
        let j = r#"[{"number":"4.0.0","ruby_version":">= 3.2","prerelease":false},
                    {"number":"3.1.0.pre","ruby_version":">= 0","prerelease":true},
                    {"number":"3.0.9","ruby_version":"< 3.2","prerelease":false},
                    {"number":"3.0.8","ruby_version":">= 0","prerelease":false}]"#;
        assert_eq!(newest_for_ruby(j, "2.6.10").as_deref(), Some("3.0.9"));
        assert_eq!(newest_for_ruby(j, "3.4.1").as_deref(), Some("4.0.0"));
    }

    #[test]
    fn cargo_replays_install() {
        let j = r#"{"installs":{
            "cargo-about 0.9.2 (registry+https://github.com/rust-lang/crates.io-index)":{"bins":["cargo-about"],"features":["cli"],"all_features":false,"no_default_features":false,"profile":"release"},
            "tool 0.1.0 (git+https://github.com/a/tool#0123abc)":{"bins":["tool"],"features":[],"all_features":true,"no_default_features":false,"profile":"dev"}}}"#;
        let r = cargo_recorded(j, "cargo-about").unwrap();
        assert_eq!(r.args, ["--features", "cli"]);
        assert_eq!(r.bins, ["cargo-about"]);
        assert_eq!(cargo_recorded(j, "tool").unwrap().args, ["--git", "https://github.com/a/tool", "--all-features", "--debug"]);
        assert!(cargo_recorded(j, "cargo").is_none());
    }

    #[test]
    fn cargo_retries_with_suggested_features() {
        let out = vec![
            "warning: none of the package's binaries are available for install using the selected features".to_string(),
            "  bin \"cargo-about\" requires the features: `cli`".to_string(),
            "Consider enabling some of the needed features by passing, e.g., `--features=\"cli\"`".to_string(),
        ];
        assert_eq!(cargo_suggested_features(&out).as_deref(), Some("cli"));
        let c = Cmd::new("cargo", &["install", "--locked", "cargo-about"]);
        let (next, _) = Cargo.retry(&c, &out).unwrap();
        assert_eq!(next.args, ["install", "--locked", "--features", "cli", "cargo-about"]);
        // Already had it: no second retry.
        assert!(Cargo.retry(&next, &out).is_none());
        assert!(Cargo.retry(&c, &["Done".to_string()]).is_none());
    }

    #[test]
    fn pip_version_text() {
        assert_eq!(pip_version("pip 24.0 from /opt/homebrew/lib/python3.13/site-packages/pip (python 3.13)\n"), "pip 24.0 · Python 3.13");
        assert_eq!(pip_version("pip 9.0"), "pip 9.0");
    }

    #[test]
    fn npm_outdated() {
        let p = parse_outdated_map(r#"{"typescript":{"current":"5.3.0","wanted":"5.3.3","latest":"5.4.0"}}"#).unwrap();
        assert_eq!(p[0].latest.as_deref(), Some("5.4.0"));
        assert_eq!(p[0].version.as_deref(), Some("5.3.0"));
    }

    #[test]
    fn poetry_show() {
        let p = parse_poetry("requests (!) 2.31.0 Python HTTP for Humans.\nrich 13.7.0 Rich text\n", false);
        assert_eq!(p[0].version.as_deref(), Some("2.31.0"));
        assert_eq!(p[1].description.as_deref(), Some("Rich text"));
        let o = parse_poetry("rich 13.7.0 13.7.1 Rich text\n", true);
        assert_eq!(o[0].latest.as_deref(), Some("13.7.1"));
    }

    #[test]
    fn cargo_list() {
        let p = parse_cargo_list("ripgrep v14.1.0:\n    rg\nmytool v0.1.0 (/Users/me/mytool):\n    mytool\n");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].version.as_deref(), Some("14.1.0"));
        assert_eq!(p[1].kind.as_deref(), Some("local"));
    }

    #[test]
    fn gems() {
        let p = parse_gem("rake (13.1.0, default: 13.0.6)\nbundler (default: 2.4.10)\nminitest (5.20.0 < 5.21.0)\n");
        assert_eq!(p[0].version.as_deref(), Some("13.1.0"));
        assert_eq!(p[1].version.as_deref(), Some("2.4.10"));
        assert_eq!(p[2].latest.as_deref(), Some("5.21.0"));
    }

    #[test]
    fn uv_tools() {
        let p = parse_uv_tools("ruff v0.4.1\n- ruff\nhttpie v3.2.2\n- http\n- https\n");
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].version.as_deref(), Some("3.2.2"));
    }
}
