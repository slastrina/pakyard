//! `pls`: Pakyard from the terminal. Politely ask your computer to install, update and run
//! things:
//!
//! ```text
//! pls install ripgrep                 # finds it in Homebrew, winget, apt, npm, cargo, …
//! pls install localsend/localsend     # an app from its GitHub releases
//! pls update                          # everything that's out of date
//! pls run deploy                      # a shortcut you bound with `pls bind`
//! ```
//!
//! It uses the same package managers, release installer and saved list as the window. App
//! list changes go through the inbox the window merges, so the two never overwrite each
//! other's saves; shortcuts live in their own file.

use crate::store::AppOptions;
use crate::agents::mcp::{self, InboxApp};
use crate::exec::{self, Out};
use crate::history;
use crate::managers::{self, sources as psrc, Manager, Package, Scope};
use crate::shortcuts::{self, Shortcut};
use crate::sources;
use crate::store::{Data, TrackedApp};
use crate::updates;
use serde::{Deserialize, Serialize};
use futures_util::future::join_all;
use serde_json::json;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;

const VERSION: &str = env!("CARGO_PKG_VERSION");

// ── Output ──────────────────────────────────────────────────────────────────────────

fn color() -> bool {
    std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal()
}
fn paint(code: &str, s: &str) -> String {
    if color() {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}
fn bold(s: &str) -> String {
    paint("1", s)
}
fn dim(s: &str) -> String {
    paint("2", s)
}
fn green(s: &str) -> String {
    paint("32", s)
}
fn yellow(s: &str) -> String {
    paint("33", s)
}
fn red(s: &str) -> String {
    paint("31", s)
}
fn accent(s: &str) -> String {
    paint("38;5;208", s)
}

fn say(s: impl AsRef<str>) {
    eprintln!("{}", s.as_ref());
}
fn fail(s: impl AsRef<str>) -> i32 {
    eprintln!("{} {}", red("✗"), s.as_ref());
    1
}

fn short(s: &str, n: usize) -> String {
    let s = s.lines().next().unwrap_or("").trim();
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>())
    }
}

/// Prints rows as aligned columns.
fn table(rows: &[Vec<String>]) {
    let visible = |s: &str| {
        let mut n = 0;
        let mut esc = false;
        for c in s.chars() {
            match (esc, c) {
                (false, '\x1b') => esc = true,
                (true, 'm') => esc = false,
                (false, _) => n += 1,
                _ => {}
            }
        }
        n
    };
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..cols).map(|i| rows.iter().filter_map(|r| r.get(i)).map(|c| visible(c)).max().unwrap_or(0)).collect();
    for r in rows {
        let mut line = String::from("  ");
        for (i, c) in r.iter().enumerate() {
            line.push_str(c);
            if i + 1 < r.len() {
                line.push_str(&" ".repeat(widths[i].saturating_sub(visible(c)) + 2));
            }
        }
        println!("{}", line.trim_end());
    }
}

fn ask(question: &str, default_yes: bool) -> bool {
    if !std::io::stdin().is_terminal() {
        return default_yes;
    }
    eprint!("{} {} ", question, dim(if default_yes { "[Y/n]" } else { "[y/N]" }));
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    match line.trim().to_ascii_lowercase().as_str() {
        "" => default_yes,
        a => a.starts_with('y'),
    }
}

// ── Arguments ───────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct Opts {
    with: Option<String>,
    /// Narrows a manager's packages: "cask" or "formula" for Homebrew, "dev" for a project's
    /// dev dependencies.
    kind: Option<String>,
    dir: Option<PathBuf>,
    yes: bool,
    json: bool,
    system: bool,
    pre: bool,
    track_only: bool,
    dry_run: bool,
    here: bool,
    rest: Vec<String>,
}

/// `--brew`, `--npm`, `--chocolatey`…: shorthand for --with, by id or a common name.
fn manager_flag(flag: &str) -> Option<&'static str> {
    let name = flag.strip_prefix("--")?;
    Some(match name {
        "homebrew" => "brew",
        "chocolatey" => "choco",
        "apt-get" => "apt",
        "yum" => "dnf",
        "app-store" | "appstore" | "mac-app-store" => "mas",
        "pip3" => "pip",
        "rubygems" | "gems" => "gem",
        "windows-update" => "windowsupdate",
        "microsoft-store" | "ms-store" => "msstore",
        "macos-update" | "software-update" => "softwareupdate",
        x => managers::all().iter().map(|m| m.meta().id).find(|id| *id == x)?,
    })
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut it = args.iter();
    let set_with = |o: &mut Opts, id: &str| -> Result<(), String> {
        match &o.with {
            Some(w) if !w.eq_ignore_ascii_case(id) => Err(format!("Pick one package manager: --{w} or --{id}")),
            _ => {
                o.with = Some(id.to_string());
                Ok(())
            }
        }
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--cask" | "--casks" | "--brew-cask" | "--brew-casks" => {
                set_with(&mut o, "brew")?;
                o.kind = Some("cask".into());
            }
            "--formula" | "--formulae" | "--brew-formula" | "--brew-formulae" => {
                set_with(&mut o, "brew")?;
                o.kind = Some("formula".into());
            }
            "--dev" | "-D" | "--save-dev" => o.kind = Some("dev".into()),
            "--with" | "-w" | "--using" => {
                let m = it.next().ok_or("--with needs a package manager, like --with brew")?.to_ascii_lowercase();
                set_with(&mut o, &m)?;
            }
            "--dir" | "-C" | "--in" => {
                let d = it.next().ok_or("--dir needs a folder")?;
                let p = PathBuf::from(d);
                let p = if p.is_relative() { std::env::current_dir().unwrap_or_default().join(p) } else { p };
                o.dir = Some(p.canonicalize().map_err(|_| format!("{d} isn't a folder"))?);
            }
            "--here" => o.here = true,
            "--yes" | "-y" => o.yes = true,
            "--json" => o.json = true,
            "--system" | "--os" => o.system = true,
            "--pre" | "--prerelease" | "--prereleases" => o.pre = true,
            "--track-only" | "--track" => o.track_only = true,
            "--dry-run" | "-n" => o.dry_run = true,
            "--" => {
                o.rest.extend(it.by_ref().cloned());
            }
            s if s.starts_with("--with=") => set_with(&mut o, &s["--with=".len()..].to_ascii_lowercase())?,
            s if manager_flag(s).is_some() => set_with(&mut o, manager_flag(s).unwrap_or_default())?,
            s if s.starts_with('-') && s.len() > 1 && o.rest.is_empty() => return Err(format!("Unknown option {s}. See pls help")),
            _ => o.rest.push(a.clone()),
        }
    }
    if let Some(w) = &o.with {
        o.with = Some(w.to_ascii_lowercase());
    }
    // A dev dependency belongs to a project: this folder, unless --dir says another.
    if o.kind.as_deref() == Some("dev") && o.dir.is_none() {
        o.dir = std::env::current_dir().ok();
    }
    Ok(o)
}

// ── Entry ───────────────────────────────────────────────────────────────────────────

/// Runs `pls <args>` and returns the exit code.
pub fn main(args: Vec<String>) -> i32 {
    if cfg!(feature = "store") {
        return fail("This edition of Pakyard doesn't include pls. Get the full one from iokig.com/pakyard.");
    }
    let Some(cmd) = args.first().map(|s| s.to_ascii_lowercase()) else {
        help();
        return 0;
    };
    let rest = &args[1..];
    // `run` hands everything after the name to the program untouched.
    if matches!(cmd.as_str(), "run" | "r" | "start" | "launch") {
        return run(rest);
    }
    let o = match parse(rest) {
        Ok(o) => o,
        Err(e) => {
            say(red(&e));
            return 2;
        }
    };
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    // Meanwhile, see whether a newer Pakyard is out (from the cache, or GitHub once a day),
    // and mention it after the command's own output.
    let quiet = o.json || !std::io::stderr().is_terminal() || matches!(cmd.as_str(), "version" | "-v" | "-V" | "--version" | "update" | "upgrade" | "up" | "u" | "outdated" | "updates" | "check" | "_names" | "completions" | "completion");
    let notice = (!quiet).then(|| rt.spawn(pakyard_newer(false)));
    let code = rt.block_on(async {
        match cmd.as_str() {
            "install" | "i" | "add" | "get" => install(&o).await,
            "uninstall" | "remove" | "rm" | "delete" => uninstall(&o).await,
            "update" | "upgrade" | "up" | "u" => update(&o).await,
            "outdated" | "updates" | "check" => outdated(&o).await,
            "search" | "s" | "find" => search(&o).await,
            "list" | "ls" => list(&o).await,
            "info" | "show" => info(&o).await,
            "track" => track(&o).await,
            "hold" | "pin" => hold(&o, true).await,
            "unhold" | "unpin" => hold(&o, false).await,
            "history" | "log" => history_cmd(&o),
            "cleanup" | "clean" => cleanup_cmd(&o).await,
            "setup" => setup_cmd(&o).await,
            "back" | "rollback" | "downgrade" => back(&o),
            "untrack" | "forget" => untrack(&o),
            "bind" | "alias" => bind(&o),
            "unbind" | "unalias" => unbind(&o),
            "shortcuts" | "binds" | "aliases" => shortcuts_list(&o),
            "managers" | "doctor" => managers_cmd(&o).await,
            "discover" | "lists" | "browse" | "catalog" => discover(&o).await,
            "source" | "sources" | "repo" | "repos" | "repository" | "repositories" | "tap" | "taps" | "untap" | "bucket" | "buckets" | "remote" | "remotes" | "registry" | "registries" => {
                source_cmd(&cmd, o).await
            }
            "open" | "window" | "ui" => open_window(),
            "completions" | "completion" => completions(&o),
            "_names" => {
                for s in shortcuts::load() {
                    println!("{}", s.name);
                }
                0
            }
            "thanks" | "thx" | "ty" | "thank" => {
                println!("{} Any time.", accent("♥"));
                println!("  {}", dim("Pakyard is free. If it saved you some time: ko-fi.com/slastrina"));
                0
            }
            "help" | "-h" | "--help" => {
                help();
                0
            }
            "version" | "-v" | "-V" | "--version" => version_cmd(&o).await,
            "changelog" | "notes" | "whatsnew" | "release-notes" => changelog(&o).await,
            other => {
                // `pls ripgrep` reads as a request to install it, but ask first.
                say(format!("{} isn't a pls command.", bold(other)));
                if !std::io::stdin().is_terminal() {
                    say(dim("See pls help."));
                    return 2;
                }
                if shortcuts::find(other).is_some() {
                    say(format!("There's a shortcut called {other}: {}", accent(&format!("pls run {other}"))));
                    return 2;
                }
                if ask(&format!("Did you mean {}?", accent(&format!("pls install {other}"))), false) {
                    let mut o = o;
                    o.rest.insert(0, other.to_string());
                    install(&o).await
                } else {
                    2
                }
            }
        }
    });
    if let Some(h) = notice {
        if let Ok(Ok(Some(v))) = rt.block_on(async { tokio::time::timeout(std::time::Duration::from_millis(1500), h).await }) {
            say(format!("\n{} Pakyard {} is out (you have {}): {}", accent("↑"), bold(&v), updates::CURRENT, accent("pls update pakyard")));
        }
    }
    code
}

fn help() {
    let c = |s: &str| accent(s);
    println!(
        "{}  {}\n",
        bold("pls"),
        dim(&format!("ask your computer nicely · Pakyard {VERSION} · iokig.com/pakyard"))
    );
    let rows: Vec<(String, &str)> = vec![
        (c("pls install <name>"), "install a package; pls looks in every package manager you have"),
        (c("pls install <owner/repo | link>"), "install an app from its GitHub, GitLab or Codeberg releases"),
        (c("pls uninstall <name>"), "remove a package, or an app Pakyard installed"),
        (c("pls update [name]"), "update one thing, or everything that's out of date"),
        (c("pls outdated"), "what has an update waiting"),
        (c("pls search <words>"), "search every package manager at once"),
        (c("pls list"), "apps Pakyard tracks (--with <manager> for its packages)"),
        (c("pls info <name | repo>"), "the newest release, and which file fits this computer"),
        (c("pls track <repo>"), "watch an app's releases without installing (--track-only)"),
        (c("pls untrack <app>"), "stop watching an app"),
        (c("pls hold <name> · pls unhold <name>"), "keep an app or package at its version, out of pls update"),
        (c("pls back <app>"), "put back the copy the last update of an app replaced"),
        (c("pls history [words]"), "what was installed, updated and removed, and what failed"),
        (c("pls cleanup"), "what old versions and caches take up, and clear it (asks first)"),
        (c("pls setup save <file>"), "save this computer's apps and packages to a file"),
        (c("pls setup <file>"), "install what's missing here from a saved file"),
        (c("pls run <name> [args…]"), "run a shortcut, a tracked app, or any installed app"),
        (c("pls bind <name> <app | script | command>"), "make a shortcut for pls run (--here runs it in this folder)"),
        (c("pls unbind <name>"), "delete a shortcut"),
        (c("pls shortcuts"), "list your shortcuts"),
        (c("pls sources"), "taps, repositories, buckets, remotes and registries each manager uses"),
        (c("pls source add <name> [url]"), "add one: user/repo, ppa:user/name, copr:user/project, flathub, @scope <url>…"),
        (c("pls source remove <name>"), "remove one"),
        (c("pls tap <user/repo> · pls untap"), "Homebrew taps (also: pls bucket for Scoop, pls remote for Flatpak)"),
        (c("pls discover [list | words]"), "iokig's apps and the curated lists; pls install <app> installs one"),
        (c("pls managers"), "which package managers pls can use here"),
        (c("pls version · pls changelog [all | version]"), "this Pakyard, whether a newer one is out, and the release notes"),
        (c("pls open"), "open the Pakyard window"),
        (c("pls completions <zsh|bash|fish|powershell>"), "tab completion for your shell"),
    ];
    let w = rows.iter().map(|(a, _)| a.chars().count()).max().unwrap_or(0);
    for (a, b) in &rows {
        println!("  {a}{}  {}", " ".repeat(w.saturating_sub(a.chars().count())), dim(b));
    }
    println!("\n{}", bold("Options"));
    for (a, b) in [
        ("--with <manager>", "use one package manager: brew, winget, choco, scoop, apt, dnf, pacman, flatpak, snap, npm, pnpm, yarn, pip, pipx, poetry, uv, cargo, gem, mas"),
        ("--brew, --npm, …", "the same, shorter: --<manager> for any of them"),
        ("--cask, --formula", "only Homebrew casks, or only formulae (also --brew-cask)"),
        ("--dev, -D", "a project's dev dependency (npm, pnpm, Yarn, Poetry, uv), in this folder"),
        ("--dir <folder>", "a project's own packages (npm, pnpm, Yarn, pip venv, Poetry, uv)"),
        ("--system", "pls update and outdated include OS updates too"),
        ("--pre", "consider pre-releases"),
        ("-n, --dry-run", "show what would happen, change nothing"),
        ("-y, --yes", "don't ask, pick the first match"),
        ("--json", "machine-readable output from list, outdated, search, info, managers"),
    ] {
        println!("  {}{}  {}", c(a), " ".repeat(18usize.saturating_sub(a.chars().count())), dim(b));
    }
    println!("\n{}", bold("Examples"));
    for e in [
        "pls install ripgrep",
        "pls install --with cargo bat",
        "pls install docker --cask",
        "pls install vitest --dev",
        "pls tap slastrina/tap",
        "pls source add ppa:deadsnakes/ppa",
        "pls install https://github.com/localsend/localsend",
        "pls update --system -y",
        "pls update typescript --dir ~/code/site",
        "pls bind notes /Applications/Obsidian.app",
        "pls bind deploy \"npm run build && npx wrangler deploy\" --here",
        "pls run deploy",
    ] {
        println!("  {}", dim(&format!("$ {e}")));
    }
}

// ── Package managers ────────────────────────────────────────────────────────────────

fn scope(o: &Opts) -> Scope {
    Scope { dir: o.dir.clone() }
}

fn installed(m: &dyn Manager) -> bool {
    crate::platform::find_program(m.meta().program).is_some()
}

/// The package managers a command should use: the one named with --with, a project's
/// managers with --dir, or every system-wide one installed here (OS updaters only with
/// `include_system`).
fn pick_managers(o: &Opts, data: &Data, include_system: bool) -> Result<Vec<&'static dyn Manager>, String> {
    if let Some(id) = &o.with {
        let m = managers::get(id).ok_or_else(|| format!("pls doesn't know a package manager called {id}. See pls managers"))?;
        if !m.meta().platforms.contains(&crate::platform::current().os) {
            return Err(format!("{} isn't available on this OS", m.meta().name));
        }
        if !installed(m) {
            return Err(format!("{} isn't installed here", m.meta().name));
        }
        return Ok(vec![m]);
    }
    if let Some(dir) = &o.dir {
        let found: Vec<_> = managers::detect_project(dir).into_iter().filter_map(managers::get).filter(|m| installed(*m)).collect();
        if found.is_empty() {
            return Err(format!("No project package manager found in {}", dir.display()));
        }
        return Ok(found);
    }
    Ok(managers::for_this_os()
        .into_iter()
        .filter(|m| m.meta().global && (include_system || !m.meta().system))
        .filter(|m| !data.settings.hidden_managers.iter().any(|h| h == m.meta().id))
        .filter(|m| installed(*m))
        .collect())
}

/// --cask / --formula keep only that kind of Homebrew package.
fn kind_ok(p: &Package, o: &Opts) -> bool {
    match o.kind.as_deref() {
        Some(k @ ("cask" | "formula")) => p.kind.as_deref() == Some(k),
        _ => true,
    }
}

fn matches(p: &Package, q: &str) -> bool {
    let q = q.to_ascii_lowercase();
    let id = p.id.to_ascii_lowercase();
    // Also a Homebrew tap's user/tap/name and winget's Publisher.Name, but not an npm
    // @scope/name (that's a different package).
    id == q
        || p.name.to_ascii_lowercase() == q
        || (!id.starts_with('@') && id.matches('/').count() >= 2 && id.rsplit('/').next() == Some(q.as_str()))
        || (id.contains('.') && !id.contains('/') && id.rsplit('.').next() == Some(q.as_str()))
}

/// Managers that search the same registry as one already in the list (pnpm and Yarn read
/// npm's; uv reads PyPI like pip): searched once, through the first.
fn same_registry(id: &str) -> &str {
    match id {
        "pnpm" | "yarn" => "npm",
        "uv" | "pipx" | "poetry" => "pip",
        x => x,
    }
}

async fn search_all(ms: &[&'static dyn Manager], s: &Scope, q: &str) -> Vec<(&'static dyn Manager, anyhow::Result<Vec<Package>>)> {
    let mut seen = std::collections::HashSet::new();
    let unique: Vec<_> = ms.iter().filter(|m| m.meta().search && seen.insert(same_registry(m.meta().id))).collect();
    join_all(unique.into_iter().map(|m| async move { (*m, m.search(s, q).await) })).await
}

fn searched(ms: &[&'static dyn Manager]) -> String {
    let mut seen = std::collections::HashSet::new();
    ms.iter().filter(|m| m.meta().search && seen.insert(same_registry(m.meta().id))).map(|m| m.meta().id).collect::<Vec<_>>().join(", ")
}

fn label(m: &dyn Manager) -> String {
    format!("{:<8}", m.meta().id)
}

/// Picks one of several candidates, asking when it's not obvious.
fn choose<'a, T>(what: &str, items: &'a [T], show: impl Fn(&T) -> String, o: &Opts) -> Option<&'a T> {
    match items.len() {
        0 => None,
        1 => items.first(),
        _ if o.yes || !std::io::stdin().is_terminal() => items.first(),
        _ => {
            say(format!("{what}:"));
            for (i, it) in items.iter().enumerate() {
                say(format!("  {} {}", accent(&format!("{}.", i + 1)), show(it)));
            }
            eprint!("Which one? {} ", dim("[1]"));
            let _ = std::io::stderr().flush();
            let mut line = String::new();
            let _ = std::io::stdin().lock().read_line(&mut line);
            let n = line.trim();
            if n.is_empty() {
                return items.first();
            }
            n.parse::<usize>().ok().filter(|n| *n >= 1).and_then(|n| items.get(n - 1))
        }
    }
}

async fn run_change(o: &Opts, title: &str, cmd: anyhow::Result<exec::Cmd>) -> bool {
    let cmd = match cmd {
        Ok(c) => c,
        Err(e) => {
            fail(format!("{title}: {e}"));
            return false;
        }
    };
    if o.dry_run {
        say(format!("{} {}", dim("would run"), cmd.display()));
        return true;
    }
    say(format!("{} {}", accent("›"), bold(title)));
    match exec::stream(Out::Terminal, "pls", &cmd).await {
        Ok(()) => {
            say(format!("{} {title}", green("✓")));
            true
        }
        Err(e) => {
            fail(format!("{title}: {e}"));
            false
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Change {
    Install,
    Upgrade,
    UpgradeAll,
}

/// An install or update that's checked afterwards: an exit code of 0 isn't proof it worked
/// (cargo installs nothing for a crate whose programs need a feature, and says 0). The
/// manager gets one retry when its output says what was missing.
async fn run_pkg(o: &Opts, title: &str, m: &'static dyn Manager, s: &Scope, change: Change, p: Option<&Package>) -> bool {
    use crate::managers::verify;
    let cmd = match (change, p) {
        (Change::Install, Some(p)) => m.install(s, p),
        (Change::Upgrade, Some(p)) => m.upgrade(s, Some(p)),
        _ => m.upgrade(s, None),
    };
    let cmd = match cmd {
        Ok(c) => c,
        Err(e) => {
            fail(format!("{title}: {e}"));
            return false;
        }
    };
    if o.dry_run {
        say(format!("{} {}", dim("would run"), cmd.display()));
        return true;
    }
    say(format!("{} {}", accent("›"), bold(title)));
    let before = verify::before(m, s, change == Change::UpgradeAll).await;
    let tee = m.reads_output();
    let log = |ok: bool, note: Option<&str>| {
        let verb = if change == Change::Install { "install" } else { "update" };
        history::record(history::packages(m.meta().id, s.dir.as_deref(), verb, "pls", p.map(std::slice::from_ref).unwrap_or_default(), ok, note.map(String::from)));
    };
    let mut ran = match exec::stream_lines(Out::Terminal, "pls", &cmd, tee).await {
        Ok(r) => r,
        Err(e) => {
            fail(format!("{title}: {e}"));
            return false;
        }
    };
    if change != Change::UpgradeAll {
        if let Some((again, why)) = m.retry(&cmd, &ran.lines) {
            say(yellow(&format!("! {why}")));
            match exec::stream_lines(Out::Terminal, "pls", &again, tee).await {
                Ok(r) => ran = r,
                Err(e) => {
                    fail(format!("{title}: {e}"));
                    return false;
                }
            }
        }
    }
    if let (Change::UpgradeAll, Some(b)) = (change, &before) {
        crate::record_all(m, s, b, "pls", None).await;
    }
    if !ran.ok {
        log(false, ran.lines.last().map(String::as_str));
        fail(format!("{title}: exited with code {}", ran.code.unwrap_or(-1)));
        return false;
    }
    let check = match (change, p) {
        (Change::Install, Some(p)) => verify::Change::Install(p),
        (Change::Upgrade, Some(p)) => verify::Change::Upgrade(p),
        _ => verify::Change::UpgradeAll(before),
    };
    match verify::check(m, s, check).await {
        Some(w) => {
            log(false, Some(&w));
            fail(format!("{title}: {w}"));
            false
        }
        None => {
            log(true, None);
            say(format!("{} {title}", green("✓")));
            true
        }
    }
}

// ── Apps from releases ──────────────────────────────────────────────────────────────

/// "owner/repo", a repository link, or host/owner/repo; not an npm @scope/name or a
/// Homebrew tap's user/tap/formula.
fn is_repo(s: &str) -> bool {
    if s.starts_with('@') {
        return false;
    }
    if s.contains("://") || s.starts_with("git@") {
        return true;
    }
    let parts: Vec<&str> = s.trim_end_matches('/').split('/').collect();
    match parts.len() {
        2 => !parts[0].contains('.') && parts.iter().all(|p| !p.is_empty()),
        n if n >= 3 => parts[0].contains('.'),
        _ => false,
    }
}

fn find_app<'a>(data: &'a Data, q: &str) -> Option<&'a TrackedApp> {
    let q = q.trim().to_ascii_lowercase();
    data.apps.iter().find(|a| {
        a.name.to_ascii_lowercase() == q || a.repo.path.to_ascii_lowercase() == q || a.repo.name().to_ascii_lowercase() == q || a.repo.web_url().to_ascii_lowercase() == q
    })
}

fn tracked<'a>(data: &'a Data, repo: &sources::Repo) -> Option<&'a TrackedApp> {
    data.apps.iter().find(|a| &a.repo == repo)
}

/// The release to offer here, and a newer one that has nothing for this computer.
async fn newest(repo: &sources::Repo, data: &Data, o: &AppOptions) -> Result<(sources::Release, Option<String>), String> {
    let rel = sources::releases(&sources::client(), repo, &mcp::tokens(data)).await.map_err(|e| e.to_string())?;
    let (latest, ahead) = crate::offered(crate::platform::current(), &rel, o);
    Ok((latest.ok_or_else(|| format!("{} has no releases yet", repo.path))?, ahead))
}

fn ahead_note(ahead: &str, version: &str) -> String {
    format!("{ahead} has no download for this computer yet, so this is {version}")
}

/// Downloads and installs the newest release of `repo`, then tells the window about it.
async fn install_release(o: &Opts, data: &Data, input: &str) -> i32 {
    let repo = match sources::parse(input) {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let known = tracked(data, &repo);
    let pre = o.pre || known.is_some_and(|a| a.options.prereleases);
    say(format!("{} {} {}", accent("›"), bold(&repo.path), dim(&format!("· {}", repo.host))));
    let options = AppOptions { prereleases: pre, track_only: o.track_only || known.is_some_and(|a| a.options.track_only), ..known.map(|a| a.options.clone()).unwrap_or_default() };
    let (release, ahead) = match newest(&repo, data, &options).await {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let name = known.map(|a| a.name.clone()).unwrap_or_else(|| repo.name().to_string());
    if o.track_only || known.is_some_and(|a| a.options.track_only) {
        return track_repo(&repo, &name, None, true, &release.version);
    }
    let filter = known.and_then(|a| a.options.asset_filter.clone());
    let ranked = crate::assets::rank(crate::platform::current(), &release.assets, filter.as_deref());
    let Some((asset, _)) = ranked.first() else {
        say(format!("{} {} {} has nothing that installs on this computer.", yellow("!"), name, release.version));
        if ask("Track it anyway, so you hear about new releases?", true) {
            return track_repo(&repo, &name, None, true, &release.version);
        }
        return 1;
    };
    if let Some(v) = &ahead {
        say(format!("{} {}", yellow("!"), ahead_note(v, &release.version)));
    }
    if let Some(v) = known.and_then(|a| a.installed_version.as_deref()) {
        if !crate::version::is_newer(&release.version, v) && !o.yes {
            say(format!("{} {name} {v} is already the newest.", green("✓")));
            if !ask("Install it again?", false) {
                return 0;
            }
        }
    }
    say(format!("  {} {}  {}", release.version, dim(&asset.name), dim(&format!("{:.1} MB", asset.size as f64 / 1_048_576.0))));
    if o.dry_run {
        say(dim("  (dry run: nothing downloaded)"));
        return 0;
    }
    let tokens = mcp::tokens(data);
    let token = tokens.for_repo(&repo).map(String::from);
    let http = sources::client();
    let from = known.and_then(|a| a.installed_version.clone());
    let opts = crate::install::Options {
        keep: data.settings.keep_previous,
        at: known.and_then(|a| a.installed_path.clone()).map(PathBuf::from),
        downgrade: from.as_deref().is_some_and(|v| crate::version::is_newer(v, &release.version)),
        ..Default::default()
    };
    let result = async {
        let file = crate::install::download(Out::Terminal, "pls", "pls", &http, asset, &release.assets, &repo, token.as_deref()).await?;
        crate::install::install(Out::Terminal, "pls", &file, &name, &opts).await
    }
    .await;
    history::record(vec![history::Entry {
        source: "app".into(),
        id: known.map(|a| a.id.clone()).unwrap_or_default(),
        name: name.clone(),
        action: if from.is_some() { "update" } else { "install" }.into(),
        from: from.clone(),
        to: Some(release.version.clone()),
        ok: result.is_ok(),
        note: result.as_ref().err().map(|e| e.to_string()),
        by: "pls".into(),
        ..Default::default()
    }]);
    match result {
        Ok(done) => {
            let _ = mcp::push_inbox(InboxApp {
                url: repo.web_url(),
                name: Some(name.clone()),
                installed_version: Some(release.version.clone()),
                installed_path: done.path.clone(),
                previous: from.zip(done.previous.clone()).map(|(version, path)| crate::store::Previous { version, path }),
                ..Default::default()
            });
            if done.handed_off {
                say(format!("{} Handed {name} {} to the installer: finish there.", green("✓"), release.version));
            } else {
                say(format!(
                    "{} Installed {name} {}{}",
                    green("✓"),
                    release.version,
                    done.path.map(|p| dim(&format!(" → {p}"))).unwrap_or_default()
                ));
            }
            if known.is_none() {
                say(dim("  Pakyard tracks it now and will tell you about new releases."));
            }
            0
        }
        Err(e) => fail(format!("{name}: {e}")),
    }
}

fn track_repo(repo: &sources::Repo, name: &str, installed: Option<String>, track_only: bool, latest: &str) -> i32 {
    match mcp::push_inbox(InboxApp { url: repo.web_url(), name: Some(name.into()), installed_version: installed, track_only, ..Default::default() }) {
        Ok(()) => {
            say(format!("{} Tracking {name} (newest {latest}). Pakyard will tell you about new releases.", green("✓")));
            0
        }
        Err(e) => fail(e),
    }
}

// ── Commands ────────────────────────────────────────────────────────────────────────

fn need<'a>(o: &'a Opts, what: &str) -> Result<&'a str, i32> {
    o.rest.first().map(String::as_str).ok_or_else(|| {
        say(format!("{} {}", red("✗"), what));
        2
    })
}

async fn install(o: &Opts) -> i32 {
    if o.rest.is_empty() {
        say(red("✗ What should pls install? Like pls install ripgrep, or pls install owner/repo"));
        return 2;
    }
    let data = mcp::load();
    let mut code = 0;
    for thing in o.rest.clone() {
        let c = install_one(o, &data, &thing).await;
        if c != 0 {
            code = c;
        }
    }
    code
}

async fn install_one(o: &Opts, data: &Data, thing: &str) -> i32 {
    if o.with.is_none() && o.dir.is_none() {
        if is_repo(thing) {
            return install_release(o, data, thing).await;
        }
        if let Some(a) = find_app(data, thing) {
            return install_release(o, data, &a.repo.web_url()).await;
        }
        if let Some(code) = install_from_lists(o, data, thing).await {
            return code;
        }
    }
    let ms = match pick_managers(o, data, false) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    let s = scope(o);
    let names = searched(&ms);
    say(dim(&format!("Looking for {thing} in {names}…")));
    let found = search_all(&ms, &s, thing).await;
    let mut exact: Vec<(&'static dyn Manager, Package)> = vec![];
    let mut near: Vec<(&'static dyn Manager, Package)> = vec![];
    for (m, r) in &found {
        if let Ok(list) = r {
            for p in list.iter().filter(|p| kind_ok(p, o)) {
                if matches(p, thing) {
                    exact.push((*m, p.clone()));
                } else if near.iter().filter(|(x, _)| x.meta().id == m.meta().id).count() < 3 {
                    near.push((*m, p.clone()));
                }
            }
        }
    }
    // A manager without search (or a typo'd search) can still install by exact name.
    if exact.is_empty() && o.with.is_some() && !ms[0].meta().search {
        exact.push((ms[0], Package::new(thing, None)));
    }
    if exact.is_empty() {
        let what = o.kind.as_deref().filter(|k| *k != "dev").map(|k| format!(" {k}")).unwrap_or_default();
        say(format!("{} No{what} called {} in {names}.", red("✗"), bold(thing)));
        if !near.is_empty() {
            say("Close matches:");
            for (m, p) in near.iter().take(8) {
                say(format!("  {}  {}  {}", dim(&label(*m)), accent(&p.id), dim(&short(p.description.as_deref().unwrap_or(""), 60))));
            }
            say(dim("Install one with pls install <name> --with <manager>."));
        }
        return 1;
    }
    let pick = choose(
        &format!("{} is in more than one place", bold(thing)),
        &exact,
        |(m, p)| {
            let kind = p.kind.as_deref().filter(|k| *k != "formula").map(|k| format!(" ({k})")).unwrap_or_default();
            let ver = p.latest.as_deref().or(p.version.as_deref()).map(|v| format!(" {v}")).unwrap_or_default();
            let about = p.description.as_deref().map(|d| format!("  {}", dim(&short(d, 50)))).unwrap_or_default();
            format!("{:<10} {}{}{about}", format!("{}{kind}", m.meta().name), accent(&p.id), dim(&ver))
        },
        o,
    );
    let Some((m, p)) = pick else { return fail("Nothing picked") };
    let dev = Package { kind: Some("dev".into()), ..p.clone() };
    let p = if o.kind.as_deref() == Some("dev") { &dev } else { p };
    let ok = run_pkg(o, &format!("Installing {} with {}", p.id, m.meta().name), *m, &s, Change::Install, Some(p)).await;
    if ok {
        0
    } else {
        1
    }
}

async fn uninstall(o: &Opts) -> i32 {
    let Ok(thing) = need(o, "What should pls uninstall?") else { return 2 };
    let data = mcp::load();
    if o.with.is_none() && o.dir.is_none() {
        if let Some(a) = find_app(&data, thing).or_else(|| sources::parse(thing).ok().and_then(|r| tracked(&data, &r))) {
            return uninstall_app(o, a);
        }
    }
    let ms = match pick_managers(o, &data, false) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    let s = scope(o);
    let lists = join_all(ms.iter().map(|m| {
        let s = s.clone();
        async move { (*m, m.list(&s).await) }
    }))
    .await;
    let hits: Vec<(&'static dyn Manager, Package)> =
        lists.into_iter().filter_map(|(m, r)| r.ok().map(|l| (m, l))).flat_map(|(m, l)| l.into_iter().filter(|p| matches(p, thing) && kind_ok(p, o)).map(move |p| (m, p))).collect();
    let Some((m, p)) = choose(&format!("{} is installed more than once", bold(thing)), &hits, |(m, p)| format!("{}  {}", m.meta().name, accent(&p.id)), o) else {
        return fail(format!("{thing} isn't installed by any package manager pls can see"));
    };
    if !o.yes && !o.dry_run && !ask(&format!("Remove {} ({})?", bold(&p.id), m.meta().name), true) {
        return 1;
    }
    let ok = run_change(o, &format!("Removing {} with {}", p.id, m.meta().name), m.uninstall(&s, p)).await;
    if !o.dry_run {
        history::record(history::packages(m.meta().id, s.dir.as_deref(), "uninstall", "pls", std::slice::from_ref(p), ok, None));
    }
    i32::from(!ok)
}

/// An app from releases: stop tracking it, and move what Pakyard installed to the Trash.
fn uninstall_app(o: &Opts, a: &TrackedApp) -> i32 {
    let path = a.installed_path.clone().filter(|p| std::path::Path::new(p).exists());
    let what = match &path {
        Some(p) => format!("Move {} to the Trash and stop tracking it?", bold(p)),
        None => format!("Stop tracking {}? {}", bold(&a.name), dim("(Pakyard doesn't know where it was installed, so remove it the usual way)")),
    };
    if o.dry_run {
        say(format!("{} {what}", dim("would ask:")));
        return 0;
    }
    if !o.yes && !ask(&what, path.is_none()) {
        return 1;
    }
    if let Some(p) = &path {
        if let Err(e) = crate::launch::trash(p) {
            return fail(format!("Couldn't remove {p}: {e}"));
        }
    }
    if path.is_some() {
        history::record(vec![history::Entry { source: "app".into(), id: a.id.clone(), name: a.name.clone(), action: "uninstall".into(), from: a.installed_version.clone(), ok: true, by: "pls".into(), ..Default::default() }]);
    }
    match mcp::push_inbox(InboxApp { url: a.repo.web_url(), remove: true, ..Default::default() }) {
        Ok(()) => {
            say(format!("{} {} removed from Pakyard", green("✓"), a.name));
            0
        }
        Err(e) => fail(e),
    }
}

struct Pending {
    apps: Vec<(TrackedApp, sources::Release)>,
    packages: Vec<(&'static dyn Manager, Vec<Package>)>,
    errors: Vec<(&'static dyn Manager, String)>,
    skipped_system: usize,
    /// Out of date, but held: "name (manager)".
    held: Vec<String>,
    /// Managers with something held: they can't update everything in one go.
    partly: Vec<&'static str>,
    /// A newer Pakyard, when there is one.
    pakyard: Option<String>,
}

/// Everything with an update waiting.
async fn gather(o: &Opts, data: &Data) -> Result<Pending, String> {
    let mut ms = pick_managers(o, data, o.system)?;
    // Managers turned out of update checks in Pakyard stay out, unless asked for by name.
    if o.with.is_none() {
        ms.retain(|m| !data.settings.unchecked_managers.iter().any(|h| h == m.meta().id));
    }
    let s = scope(o);
    let want_apps = o.with.is_none() && o.dir.is_none();
    let http = sources::client();
    let tokens = mcp::tokens(data);
    let apps_fut = async {
        if !want_apps {
            return vec![];
        }
        let checks = join_all(data.apps.iter().map(|a| {
            let (http, tokens) = (&http, &tokens);
            async move { (a, sources::releases(http, &a.repo, tokens).await) }
        }))
        .await;
        checks
            .into_iter()
            .filter_map(|(a, r)| {
                let (rel, ahead) = crate::offered(crate::platform::current(), &r.ok()?, &a.options);
                let rel = rel?;
                let a = &TrackedApp { latest: Some(rel.clone()), ahead, ..a.clone() };
                let newer = match &a.installed_version {
                    Some(v) => crate::version::is_newer(&rel.version, v),
                    None => false,
                };
                newer.then(|| (a.clone(), rel))
            })
            .collect::<Vec<_>>()
    };
    let pk_fut = join_all(ms.iter().map(|m| {
        let s = s.clone();
        let http = &http;
        async move {
            let mut r = m.outdated(&s).await;
            if let (true, Ok(l)) = (data.settings.security_check, &mut r) {
                crate::security::annotate(http, m.meta().id, l).await;
            }
            (*m, r)
        }
    }));
    let sys_fut = async {
        if o.system || !want_apps {
            return 0;
        }
        let sys: Vec<_> = managers::for_this_os().into_iter().filter(|m| m.meta().system && installed(*m)).collect();
        let none = Scope::default();
        join_all(sys.iter().map(|m| m.outdated(&none))).await.into_iter().filter_map(|r| r.ok()).map(|l| l.len()).sum()
    };
    let me_fut = async {
        if want_apps {
            pakyard_newer(true).await
        } else {
            None
        }
    };
    let (apps, pks, skipped_system, pakyard) = tokio::join!(apps_fut, pk_fut, sys_fut, me_fut);
    let (apps, still): (Vec<_>, Vec<_>) = apps.into_iter().partition(|(a, _)| a.held().is_none());
    let mut held: Vec<String> = still.iter().map(|(a, _)| a.name.clone()).collect();
    let mut packages = vec![];
    let mut errors = vec![];
    let mut partly = vec![];
    for (m, r) in pks {
        match r {
            Ok(l) => {
                let (l, h) = data.settings.split_held(m.meta().id, s.dir.as_deref(), l);
                held.extend(h.iter().map(|p| format!("{} ({}{})", p.name, m.meta().name, if p.security.as_ref().is_some_and(|s| s.malicious) { ", newest version reported as malicious" } else { "" })));
                if !h.is_empty() {
                    partly.push(m.meta().id);
                }
                if !l.is_empty() {
                    packages.push((m, l));
                }
            }
            Err(e) => errors.push((m, short(&e.to_string(), 90))),
        }
    }
    Ok(Pending { apps, packages, errors, skipped_system, held, partly, pakyard })
}

fn show_pending(p: &Pending) {
    if let Some(v) = &p.pakyard {
        println!("{}", bold("Pakyard"));
        table(&[vec!["Pakyard".into(), dim(updates::CURRENT), format!("→ {}", green(v)), dim(&format!("via {}", self_route()))]]);
    }
    if !p.apps.is_empty() {
        println!("{}", bold("Apps from releases"));
        table(
            &p.apps
                .iter()
                .map(|(a, r)| {
                    vec![
                        a.name.clone(),
                        dim(a.installed_version.as_deref().unwrap_or("")),
                        format!("→ {}", green(&r.version)),
                        match &a.ahead {
                            _ if a.options.track_only => dim("track only"),
                            Some(v) => dim(&format!("{v} has no download for this computer yet")),
                            None => String::new(),
                        },
                    ]
                })
                .collect::<Vec<_>>(),
        );
    }
    for (m, list) in &p.packages {
        println!("{}", bold(m.meta().name));
        table(
            &list
                .iter()
                .map(|x| {
                    let note = match &x.security {
                        Some(s) => red(&format!("fixes {} known vulnerabilit{}{}", s.fixes.len(), if s.fixes.len() == 1 { "y" } else { "ies" }, if s.severity.is_empty() { String::new() } else { format!(" ({})", s.severity) })),
                        None => String::new(),
                    };
                    vec![x.name.clone(), dim(x.version.as_deref().unwrap_or("")), format!("→ {}", green(x.latest.as_deref().unwrap_or("newer"))), note]
                })
                .collect::<Vec<_>>(),
        );
    }
    for (m, e) in &p.errors {
        say(format!("{} {}: {}", yellow("!"), m.meta().name, dim(e)));
    }
    if !p.held.is_empty() {
        say(dim(&format!("Held, so not updated: {}. Let one go with pls unhold <name>.", p.held.join(", "))));
    }
    if p.skipped_system > 0 {
        say(dim(&format!("{} system update{} waiting too: add --system to include {}.", p.skipped_system, if p.skipped_system == 1 { "" } else { "s" }, if p.skipped_system == 1 { "it" } else { "them" })));
    }
}

fn pending_json(p: &Pending) -> serde_json::Value {
    json!({
        "pakyard": { "current": updates::CURRENT, "latest": p.pakyard, "updateWith": self_route() },
        "apps": p.apps.iter().map(|(a, r)| json!({ "name": a.name, "repo": a.repo.web_url(), "installed": a.installed_version, "latest": r.version, "trackOnly": a.options.track_only })).collect::<Vec<_>>(),
        "packages": p.packages.iter().map(|(m, l)| json!({ "manager": m.meta().id, "outdated": l })).collect::<Vec<_>>(),
        "held": p.held,
        "errors": p.errors.iter().map(|(m, e)| json!({ "manager": m.meta().id, "error": e })).collect::<Vec<_>>(),
    })
}

async fn outdated(o: &Opts) -> i32 {
    let data = mcp::load();
    if !o.json {
        say(dim("Checking…"));
    }
    let p = match gather(o, &data).await {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    if o.json {
        println!("{}", serde_json::to_string_pretty(&pending_json(&p)).unwrap_or_default());
        return 0;
    }
    let n = p.apps.len() + p.packages.iter().map(|(_, l)| l.len()).sum::<usize>() + usize::from(p.pakyard.is_some());
    if n == 0 {
        say(format!("{} Everything's up to date.", green("✓")));
    }
    show_pending(&p);
    0
}

async fn update(o: &Opts) -> i32 {
    let data = mcp::load();
    if let Some(thing) = o.rest.first() {
        return update_one(o, &data, thing).await;
    }
    say(dim("Checking what's out of date…"));
    let p = match gather(o, &data).await {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let installable: Vec<_> = p.apps.iter().filter(|(a, _)| !a.options.track_only).collect();
    let n = installable.len() + p.packages.iter().filter(|(m, _)| !managers::on_its_own(m.meta().id)).map(|(_, l)| l.len()).sum::<usize>() + usize::from(p.pakyard.is_some());
    show_pending(&p);
    if n == 0 {
        say(format!("{} Everything's up to date.", green("✓")));
        return 0;
    }
    if o.dry_run {
        say(dim("(dry run: nothing changed)"));
        return 0;
    }
    if !o.yes && !ask(&format!("Update {n} thing{}?", if n == 1 { "" } else { "s" }), true) {
        return 1;
    }
    let s = scope(o);
    let mut failed = 0;
    for (a, _) in installable {
        if install_release(&Opts { yes: true, ..Default::default() }, &data, &a.repo.web_url()).await != 0 {
            failed += 1;
        }
    }
    // OS updates last: they may ask for a password or want a restart.
    let mut order: Vec<_> = p.packages.iter().collect();
    order.sort_by_key(|(m, _)| m.meta().system);
    for (m, list) in order {
        if managers::on_its_own(m.meta().id) {
            say(dim(&format!("Left out: {}. Start it with: pls update {}", m.meta().name, m.meta().id)));
            continue;
        }
        // pip (and gems) have no "upgrade everything" Pakyard trusts: one package at a time.
        // Neither does a manager with something held: updating everything would move it.
        let any_held = p.partly.contains(&m.meta().id) || data.settings.held.iter().any(|h| h.manager == m.meta().id && h.dir.as_deref().map(std::path::Path::new) == s.dir.as_deref());
        if any_held || m.upgrade(&s, None).is_err() {
            for x in list {
                if !run_pkg(o, &format!("Updating {} ({})", x.name, m.meta().name), *m, &s, Change::Upgrade, Some(x)).await {
                    failed += 1;
                }
            }
        } else if !run_pkg(o, &format!("Updating everything from {}", m.meta().name), *m, &s, Change::UpgradeAll, None).await {
            failed += 1;
        }
    }
    // Pakyard itself last, so everything else ran on the copy that started.
    if p.pakyard.is_some() && update_self(o, false).await != 0 {
        failed += 1;
    }
    if failed == 0 {
        say(format!("\n{} All done.", green("✓")));
        0
    } else {
        fail(format!("{failed} update{} didn't finish: see above", if failed == 1 { "" } else { "s" }))
    }
}

async fn update_one(o: &Opts, data: &Data, thing: &str) -> i32 {
    if o.with.is_none() && o.dir.is_none() && is_self(thing) {
        return update_self(o, true).await;
    }
    if o.with.is_none() && o.dir.is_none() {
        if let Some(a) = find_app(data, thing) {
            return install_release(o, data, &a.repo.web_url()).await;
        }
        if is_repo(thing) {
            return install_release(o, data, thing).await;
        }
    }
    let ms = match pick_managers(o, data, true) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    let s = scope(o);
    let lists = join_all(ms.iter().map(|m| {
        let s = s.clone();
        async move { (*m, m.outdated(&s).await) }
    }))
    .await;
    let hits: Vec<(&'static dyn Manager, Package)> =
        lists.into_iter().filter_map(|(m, r)| r.ok().map(|l| (m, l))).flat_map(|(m, l)| l.into_iter().filter(|p| matches(p, thing) && kind_ok(p, o)).map(move |p| (m, p))).collect();
    let Some((m, p)) = choose(&format!("{} has updates from more than one place", bold(thing)), &hits, |(m, p)| format!("{}  {}", m.meta().name, accent(&p.id)), o) else {
        say(format!("{} {} has no update waiting (or isn't installed).", green("✓"), bold(thing)));
        return 0;
    };
    let title = format!("Updating {} {} → {} ({})", p.name, p.version.as_deref().unwrap_or(""), p.latest.as_deref().unwrap_or("newest"), m.meta().name);
    if run_pkg(o, &title, *m, &s, Change::Upgrade, Some(p)).await {
        0
    } else {
        1
    }
}

async fn search(o: &Opts) -> i32 {
    let q = o.rest.join(" ");
    if q.trim().is_empty() {
        say(red("✗ Search for what? Like pls search markdown editor"));
        return 2;
    }
    let data = mcp::load();
    let ms = match pick_managers(o, &data, false) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    if !o.json {
        say(dim(&format!("Searching {}…", searched(&ms))));
    }
    let found = search_all(&ms, &scope(o), &q).await;
    if o.json {
        let v: Vec<_> = found
            .iter()
            .map(|(m, r)| match r {
                Ok(l) => json!({ "manager": m.meta().id, "results": l }),
                Err(e) => json!({ "manager": m.meta().id, "error": e.to_string() }),
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return 0;
    }
    let mut any = false;
    for (m, r) in &found {
        match r {
            Ok(l) if l.iter().any(|p| kind_ok(p, o)) => {
                any = true;
                // Exact matches first.
                let mut l = l.clone();
                l.retain(|p| kind_ok(p, o));
                l.sort_by_key(|p| !matches(p, &q));
                println!("{} {}", bold(m.meta().name), dim(&format!("({})", l.len())));
                table(
                    &l.iter()
                        .take(8)
                        .map(|p| {
                            vec![
                                accent(&p.id),
                                dim(p.latest.as_deref().or(p.version.as_deref()).unwrap_or("")),
                                dim(&p.kind.as_deref().filter(|k| *k != "formula").map(|k| format!("({k})")).unwrap_or_default()),
                                short(p.description.as_deref().unwrap_or(""), 64),
                            ]
                        })
                        .collect::<Vec<_>>(),
                );
            }
            Ok(_) => {}
            Err(e) => say(format!("{} {}: {}", yellow("!"), m.meta().name, dim(&short(&e.to_string(), 80)))),
        }
    }
    if !any {
        say(format!("Nothing found for {}.", bold(&q)));
        return 1;
    }
    say(dim("Install with pls install <name> (add --with <manager> to pick where from)."));
    0
}

async fn list(o: &Opts) -> i32 {
    let data = mcp::load();
    if o.with.is_some() || o.dir.is_some() {
        let ms = match pick_managers(o, &data, true) {
            Ok(m) => m,
            Err(e) => return fail(e),
        };
        let s = scope(o);
        let mut out = vec![];
        for m in ms {
            match m.list(&s).await.map(|l| l.into_iter().filter(|p| kind_ok(p, o)).collect::<Vec<_>>()) {
                Ok(l) => {
                    if o.json {
                        out.push(json!({ "manager": m.meta().id, "packages": l }));
                    } else {
                        println!("{} {}", bold(m.meta().name), dim(&format!("({})", l.len())));
                        table(&l.iter().map(|p| vec![p.name.clone(), dim(p.version.as_deref().unwrap_or(""))]).collect::<Vec<_>>());
                    }
                }
                Err(e) => {
                    fail(format!("{}: {e}", m.meta().name));
                }
            }
        }
        if o.json {
            println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
        }
        return 0;
    }
    if o.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&data.apps.iter().map(|a| json!({ "name": a.name, "repo": a.repo.web_url(), "installed": a.installed_version, "latest": a.latest.as_ref().map(|l| &l.version), "newerWithoutDownload": a.ahead, "trackOnly": a.options.track_only, "path": a.installed_path })).collect::<Vec<_>>()).unwrap_or_default()
        );
        return 0;
    }
    if data.apps.is_empty() {
        say("Pakyard isn't tracking any apps yet. Try pls install owner/repo, or pls list --with brew for packages.");
        return 0;
    }
    println!("{}", bold("Apps from releases"));
    table(
        &data
            .apps
            .iter()
            .map(|a| {
                let latest = a.latest.as_ref().map(|l| l.version.as_str()).unwrap_or("");
                let inst = a.installed_version.as_deref().unwrap_or("");
                let state = if a.options.track_only {
                    dim("track only")
                } else if inst.is_empty() {
                    dim("not installed")
                } else if !latest.is_empty() && crate::version::is_newer(latest, inst) {
                    yellow(&format!("→ {latest}"))
                } else {
                    green("✓")
                };
                vec![a.name.clone(), dim(&a.repo.path), if inst.is_empty() { dim("–") } else { inst.to_string() }, state]
            })
            .collect::<Vec<_>>(),
    );
    say(dim("Packages: pls list --with <manager>. Shortcuts: pls shortcuts."));
    0
}

async fn info(o: &Opts) -> i32 {
    let Ok(thing) = need(o, "Info about what? Like pls info localsend/localsend") else { return 2 };
    let data = mcp::load();
    let repo = match find_app(&data, thing).map(|a| a.repo.clone()).map(Ok).unwrap_or_else(|| sources::parse(thing)) {
        Ok(r) if is_repo(thing) || find_app(&data, thing).is_some() => r,
        _ => {
            // Not a repo: show where it's available as a package.
            return search(&Opts { rest: vec![thing.to_string()], json: o.json, with: o.with.clone(), dir: o.dir.clone(), ..Default::default() }).await;
        }
    };
    let known = tracked(&data, &repo);
    let options = AppOptions { prereleases: o.pre || known.is_some_and(|a| a.options.prereleases), ..known.map(|a| a.options.clone()).unwrap_or_default() };
    let (rel, ahead) = match newest(&repo, &data, &options).await {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let ranked = crate::assets::rank(crate::platform::current(), &rel.assets, known.and_then(|a| a.options.asset_filter.as_deref()));
    if o.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "repo": repo.web_url(), "latest": rel.version, "newerWithoutDownload": ahead, "title": rel.title, "published": rel.published_at, "url": rel.html_url,
                "forThisComputer": ranked.first().map(|(a, _)| &a.name), "assets": rel.assets.iter().map(|a| &a.name).collect::<Vec<_>>(),
                "tracked": known.is_some(), "installed": known.and_then(|a| a.installed_version.clone()),
            }))
            .unwrap_or_default()
        );
        return 0;
    }
    println!("{}  {}", bold(known.map(|a| a.name.as_str()).unwrap_or(repo.name())), dim(&repo.web_url()));
    println!("  newest     {} {}", green(&rel.version), dim(&format!("· {}", rel.published_at.as_deref().unwrap_or("").get(..10).unwrap_or(""))));
    if let Some(v) = &ahead {
        println!("  {}", yellow(&ahead_note(v, &rel.version)));
    }
    if let Some(a) = known {
        println!("  installed  {}", a.installed_version.as_deref().unwrap_or("–"));
    } else {
        println!("  {}", dim("not tracked: pls install or pls track to add it"));
    }
    match ranked.first() {
        Some((a, _)) => println!("  for here   {}  {}", accent(&a.name), dim(&format!("{:.1} MB", a.size as f64 / 1_048_576.0))),
        None => println!("  for here   {}", yellow("nothing in this release installs on this computer")),
    }
    if ranked.len() > 1 {
        println!("  {}", dim(&format!("also: {}", ranked[1..].iter().take(4).map(|(a, _)| a.name.as_str()).collect::<Vec<_>>().join(", "))));
    }
    let notes = rel.notes.lines().filter(|l| !l.trim().is_empty()).take(6).collect::<Vec<_>>();
    if !notes.is_empty() {
        println!("\n{}", dim(&notes.join("\n")));
    }
    0
}

async fn track(o: &Opts) -> i32 {
    let Ok(thing) = need(o, "Track what? Like pls track owner/repo") else { return 2 };
    let data = mcp::load();
    let repo = match sources::parse(thing) {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    if let Some(a) = tracked(&data, &repo) {
        say(format!("{} Pakyard already tracks {}.", green("✓"), a.name));
        return 0;
    }
    let (rel, _) = match newest(&repo, &data, &AppOptions { prereleases: o.pre, track_only: true, ..Default::default() }).await {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    track_repo(&repo, repo.name(), None, true, &rel.version)
}

fn untrack(o: &Opts) -> i32 {
    let Ok(thing) = need(o, "Stop tracking which app?") else { return 2 };
    let data = mcp::load();
    let Some(a) = find_app(&data, thing).or_else(|| sources::parse(thing).ok().and_then(|r| tracked(&data, &r))) else {
        return fail(format!("Pakyard isn't tracking {thing}. See pls list"));
    };
    match mcp::push_inbox(InboxApp { url: a.repo.web_url(), remove: true, ..Default::default() }) {
        Ok(()) => {
            say(format!("{} Stopped tracking {} (it stays installed).", green("✓"), a.name));
            0
        }
        Err(e) => fail(e),
    }
}

// ── Shortcuts ───────────────────────────────────────────────────────────────────────

/// Keeps an app or a package at its version (`on`), or lets it go again.
async fn hold(o: &Opts, on: bool) -> i32 {
    let data = mcp::load();
    let Some(thing) = o.rest.first() else {
        let apps = data.apps.iter().filter(|a| a.options.hold).map(|a| vec![a.name.clone(), dim("app"), dim(a.installed_version.as_deref().unwrap_or(""))]);
        let pkgs = data.settings.held.iter().map(|h| vec![h.id.clone(), dim(&h.manager), dim(&h.version.as_ref().map(|v| format!("not {v}")).unwrap_or_default())]);
        let rows: Vec<_> = apps.chain(pkgs).collect();
        if rows.is_empty() {
            say(dim("Nothing is held. pls hold <name> keeps something at its version."));
        }
        table(&rows);
        return 0;
    };
    let say_done = |name: &str| {
        say(if on {
            format!("{} {} stays where it is. {}", green("✓"), bold(name), dim(&format!("Let it go with pls unhold {thing}")))
        } else {
            format!("{} {} updates again", green("✓"), bold(name))
        });
        0
    };
    if o.with.is_none() && o.dir.is_none() {
        if let Some(a) = find_app(&data, thing) {
            return match mcp::push_inbox(InboxApp { url: a.repo.web_url(), hold: Some(on), ..Default::default() }) {
                Ok(()) => say_done(&a.name),
                Err(e) => fail(e),
            };
        }
    }
    let dir = o.dir.as_ref().map(|d| d.to_string_lossy().into_owned());
    let push = |manager: &str, id: &str| {
        let held = crate::store::Held { manager: manager.into(), id: id.into(), dir: dir.clone(), version: None };
        mcp::push_inbox(InboxApp { held: Some(held), remove: !on, ..Default::default() })
    };
    if !on {
        let hits: Vec<_> = data.settings.held.iter().filter(|h| h.id.eq_ignore_ascii_case(thing) && h.dir == dir && o.with.as_ref().is_none_or(|w| *w == h.manager)).cloned().collect();
        if hits.is_empty() {
            return fail(format!("{thing} isn't held"));
        }
        for h in &hits {
            if let Err(e) = push(&h.manager, &h.id) {
                return fail(e);
            }
        }
        return say_done(thing);
    }
    let ms = match pick_managers(o, &data, false) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    let s = scope(o);
    let lists = join_all(ms.iter().map(|m| {
        let s = s.clone();
        async move { (*m, m.list(&s).await.unwrap_or_default()) }
    }))
    .await;
    let hits: Vec<(&'static dyn Manager, Package)> = lists.into_iter().flat_map(|(m, l)| l.into_iter().filter(|p| matches(p, thing) && kind_ok(p, o)).map(move |p| (m, p))).collect();
    let Some((m, p)) = choose(&format!("{} is installed from more than one place", bold(thing)), &hits, |(m, p)| format!("{}  {}", m.meta().name, accent(&p.id)), o) else {
        return fail(format!("{thing} isn't installed"));
    };
    match push(m.meta().id, &p.id) {
        Ok(()) => say_done(&p.name),
        Err(e) => fail(e),
    }
}

fn history_cmd(o: &Opts) -> i32 {
    let q = o.rest.join(" ").to_lowercase();
    let list: Vec<_> = history::list().into_iter().filter(|e| q.is_empty() || format!("{} {} {}", e.name, e.id, e.source).to_lowercase().contains(&q)).filter(|e| o.with.as_ref().is_none_or(|w| *w == e.source)).collect();
    if o.json {
        println!("{}", serde_json::to_string_pretty(&list).unwrap_or_default());
        return 0;
    }
    if list.is_empty() {
        say(dim("Nothing in the history yet."));
        return 0;
    }
    table(
        &list
            .iter()
            .take(if q.is_empty() { 40 } else { 200 })
            .map(|e| {
                let vers = match (&e.from, &e.to) {
                    (Some(a), Some(b)) => format!("{a} → {b}"),
                    (a, b) => b.clone().or(a.clone()).unwrap_or_default(),
                };
                vec![
                    dim(&ago(e.at)),
                    if e.ok { green("✓") } else { red("✗") },
                    e.action.clone(),
                    bold(&e.name),
                    vers,
                    dim(&if e.source == "app" { "release".into() } else { e.source.clone() }),
                    if e.ok { String::new() } else { red(&short(e.note.as_deref().unwrap_or(""), 60)) },
                ]
            })
            .collect::<Vec<_>>(),
    );
    0
}

fn human(n: u64) -> String {
    match n {
        n if n >= 1_000_000_000 => format!("{:.1} GB", n as f64 / 1e9),
        n if n >= 1_000_000 => format!("{:.0} MB", n as f64 / 1e6),
        n => format!("{} KB", n / 1000),
    }
}

async fn cleanup_cmd(o: &Opts) -> i32 {
    let downloads = match crate::install::downloads_dir(Out::Terminal) {
        Ok(d) => d,
        Err(e) => return fail(e.to_string()),
    };
    if !o.json {
        say(dim("Looking…"));
    }
    let mut items = crate::cleanup::scan(&downloads).await;
    if let Some(w) = &o.with {
        items.retain(|i| i.manager == w);
    }
    if o.json {
        println!("{}", serde_json::to_string_pretty(&items).unwrap_or_default());
        return 0;
    }
    if items.is_empty() {
        say(format!("{} Nothing to clean up.", green("✓")));
        return 0;
    }
    table(&items.iter().map(|i| vec![bold(managers::get(i.manager).map_or("Pakyard", |m| m.meta().name)), i.title.clone(), i.bytes.map(|b| green(&human(b))).unwrap_or_default(), dim(&short(&i.detail, 60))]).collect::<Vec<_>>());
    if o.dry_run {
        return 0;
    }
    let mut failed = 0;
    for i in &items {
        let who = managers::get(i.manager).map_or("Pakyard", |m| m.meta().name);
        let size = i.bytes.map(|b| format!(" ({})", human(b))).unwrap_or_default();
        // -y takes everything but the copies kept for going back.
        let go = if o.yes { i.id != "previous" } else { ask(&format!("{who}: clear {}{size}?", i.title.to_lowercase()), i.id != "previous") };
        if !go {
            continue;
        }
        let r = crate::cleanup::clean(i.id, &downloads, |c| async move { exec::stream(Out::Terminal, "pls", &c).await }).await;
        match r {
            Ok(()) => say(format!("{} {who}: {} cleared", green("✓"), i.title.to_lowercase())),
            Err(e) => {
                failed += 1;
                fail(format!("{who}: {e}"));
            }
        }
    }
    i32::from(failed > 0)
}

/// `pls setup save <file>` writes this computer's setup; `pls setup <file>` installs what's
/// missing from one.
async fn setup_cmd(o: &Opts) -> i32 {
    let data = mcp::load();
    let first = match need(o, "Say what to do: pls setup save <file> on the old computer, then pls setup <file> on the new one") {
        Ok(f) => f,
        Err(c) => return c,
    };
    if matches!(first, "save" | "export") {
        let path = o.rest.get(1).cloned().unwrap_or_else(|| "pakyard-setup.json".into());
        if std::path::Path::new(&path).exists() && !o.yes && !ask(&format!("{path} is there already. Replace it?"), false) {
            return 1;
        }
        say(dim("Asking every package manager what you've installed…"));
        let v = crate::setup::capture(&data).await;
        let n: usize = v["packages"].as_object().map_or(0, |p| p.values().filter_map(|l| l.as_array()).map(Vec::len).sum());
        return match std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap_or_default()) {
            Ok(()) => {
                say(format!("{} Saved {} apps and {n} packages to {}. {}", green("✓"), data.apps.len(), bold(&path), dim("No tokens are in it.")));
                0
            }
            Err(e) => fail(format!("Couldn't write {path}: {e}")),
        };
    }
    let path = if first == "from" { o.rest.get(1).map(String::as_str).unwrap_or_default() } else { first };
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return fail(format!("Couldn't read {path}: {e}")),
    };
    let plan = match crate::setup::plan(&text, &data).await {
        Ok(p) => p,
        Err(e) => return fail(e.to_string()),
    };
    let todo: Vec<_> = plan.parts.iter().filter(|p| p.available && (!p.missing.is_empty() || !p.sources.is_empty())).collect();
    for p in &plan.parts {
        let what = if p.other_system {
            dim("not on this system")
        } else if !p.available {
            yellow(&format!("not installed here, so its {} packages are left out", p.missing.len()))
        } else if p.missing.is_empty() {
            green("all here")
        } else {
            format!("{} to install: {}", p.missing.len(), dim(&short(&p.missing.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", "), 90)))
        };
        say(format!("{}  {what}", bold(&p.name)));
    }
    if !plan.apps.is_empty() {
        say(format!("{}  {} to install: {}", bold("Apps from releases"), plan.apps.len(), dim(&short(&plan.apps.join(", "), 90))));
    }
    if todo.is_empty() && plan.apps.is_empty() {
        say(format!("{} Everything in it is here already.", green("✓")));
        return 0;
    }
    if o.dry_run || (!o.yes && !ask("Install what's missing?", true)) {
        return i32::from(!o.dry_run);
    }
    let s = Scope::default();
    let mut failed = 0;
    for part in todo {
        let Some(m) = managers::get(&part.manager) else { continue };
        for src in &part.sources {
            let add = managers::sources::add(&part.manager, &s, &src.name, src.url.as_deref()).await;
            run_change(o, &format!("Adding {}", src.name), add).await;
        }
        for p in &part.missing {
            if !run_pkg(o, &format!("Installing {} ({})", p.name, part.name), m, &s, Change::Install, Some(p)).await {
                failed += 1;
            }
        }
    }
    for a in crate::import::parse(&text).apps {
        let Ok(repo) = sources::parse(&a.url) else { continue };
        if tracked(&data, &repo).is_none() && install_release(&Opts { yes: true, track_only: a.options.track_only, ..Default::default() }, &data, &repo.web_url()).await != 0 {
            failed += 1;
        }
    }
    if failed == 0 {
        say(format!("\n{} All set up.", green("✓")));
        0
    } else {
        fail(format!("{failed} didn't install: see above"))
    }
}

fn ago(at: u64) -> String {
    let d = crate::store::now().saturating_sub(at);
    match d {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", d / 60),
        3600..86400 => format!("{}h ago", d / 3600),
        _ => format!("{}d ago", d / 86400),
    }
}

/// Puts back the copy of an app the last update replaced.
fn back(o: &Opts) -> i32 {
    let data = mcp::load();
    let thing = match need(o, "Say which app to go back on, like pls back obsidian") {
        Ok(t) => t,
        Err(c) => return c,
    };
    let Some(a) = find_app(&data, thing) else {
        return fail(format!("{thing} isn't an app Pakyard tracks. For a package, install the version you want with its package manager."));
    };
    let (Some(prev), Some(dest)) = (&a.previous, &a.installed_path) else {
        return fail(format!("There's no earlier copy of {} here. Pakyard's window can install any older release (the app's details).", a.name));
    };
    let now = a.installed_version.clone().unwrap_or_default();
    if o.dry_run {
        say(format!("{} {now} → {}", dim("would put back:"), prev.version));
        return 0;
    }
    if !o.yes && !ask(&format!("Replace {} {now} with {}?", bold(&a.name), prev.version), true) {
        return 1;
    }
    let r = crate::install::go_back(std::path::Path::new(&prev.path), std::path::Path::new(dest));
    history::record(vec![history::Entry {
        source: "app".into(),
        id: a.id.clone(),
        name: a.name.clone(),
        action: "back".into(),
        from: a.installed_version.clone(),
        to: Some(prev.version.clone()),
        ok: r.is_ok(),
        note: r.as_ref().err().map(|e| e.to_string()),
        by: "pls".into(),
        ..Default::default()
    }]);
    if let Err(e) = r {
        return fail(format!("{}: {e}", a.name));
    }
    let _ = mcp::push_inbox(InboxApp {
        url: a.repo.web_url(),
        installed_version: Some(prev.version.clone()),
        installed_path: Some(dest.clone()),
        skip_version: a.latest.as_ref().map(|l| l.version.clone()).filter(|l| crate::version::is_newer(l, &prev.version)),
        ..Default::default()
    });
    say(format!("{} {} is {} again. {}", green("✓"), a.name, prev.version, dim("That update won't be offered; the next one will.")));
    0
}

fn bind(o: &Opts) -> i32 {
    if o.rest.len() < 2 {
        say(red("✗ pls bind <name> <app | script | command>, like pls bind notes /Applications/Obsidian.app"));
        return 2;
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let dir = if o.here { Some(cwd.to_string_lossy().to_string()) } else { o.dir.as_ref().map(|d| d.to_string_lossy().to_string()) };
    match shortcuts::bind(&o.rest[0], &o.rest[1..].join(" "), dir, &cwd) {
        Ok(sc) => {
            say(format!("{} {} → {} {}", green("✓"), accent(&format!("pls run {}", sc.name)), sc.target, dim(&format!("({}{})", sc.kind, sc.dir.as_ref().map(|d| format!(", in {d}")).unwrap_or_default()))));
            0
        }
        Err(e) => fail(e.to_string()),
    }
}

fn unbind(o: &Opts) -> i32 {
    let Ok(name) = need(o, "Which shortcut?") else { return 2 };
    match shortcuts::unbind(name) {
        Ok(()) => {
            say(format!("{} Deleted the {name} shortcut", green("✓")));
            0
        }
        Err(e) => fail(e.to_string()),
    }
}

fn shortcuts_list(o: &Opts) -> i32 {
    let list = shortcuts::load();
    if o.json {
        println!("{}", serde_json::to_string_pretty(&list).unwrap_or_default());
        return 0;
    }
    if list.is_empty() {
        say("No shortcuts yet. Make one with pls bind <name> <app | script | command>.");
        return 0;
    }
    table(&list.iter().map(|s| vec![accent(&s.name), s.target.clone(), dim(&s.kind), dim(s.dir.as_deref().unwrap_or(""))]).collect::<Vec<_>>());
    0
}

/// `pls run <name> [args…]`: a shortcut, then an app Pakyard installed, then any app or
/// program by that name.
/// Where an app called `name` is: the launcher's record first, then a search of the disk.
fn launcher_path(name: &str) -> Option<PathBuf> {
    let data = mcp::load();
    let it = data.settings.launcher.iter().find(|it| it.name.eq_ignore_ascii_case(name) || it.names.iter().any(|n| n.eq_ignore_ascii_case(name)));
    if let Some(p) = it.and_then(|it| it.path.clone()).map(PathBuf::from).filter(|p| p.exists()) {
        return Some(p);
    }
    crate::launch::locate(&[name])
}

fn run(args: &[String]) -> i32 {
    let Some(name) = args.first() else {
        return shortcuts_list(&Opts::default());
    };
    // `pls run deploy -- --prod`: a leading -- only separates pls's words from the program's.
    let extra = match args.get(1).map(String::as_str) {
        Some("--") => &args[2..],
        _ => &args[1..],
    };
    let sc = shortcuts::find(name).or_else(|| {
        let data = mcp::load();
        let a = find_app(&data, name)?;
        let p = a.installed_path.clone().filter(|p| std::path::Path::new(p).exists())?;
        let kind = if p.ends_with(".app") { "app" } else { "file" };
        Some(Shortcut { name: name.clone(), target: p, kind: kind.into(), dir: None })
    });
    // A command from the launcher (Add any app → a command).
    if sc.is_none() {
        let data = mcp::load();
        if let Some(it) = data.settings.launcher.iter().find(|it| it.command.is_some() && it.name.eq_ignore_ascii_case(name)) {
            let line = it.command.clone().unwrap_or_default();
            let line = if extra.is_empty() { line } else { format!("{line} {}", extra.iter().map(|a| format!("'{}'", a.replace('\'', r"'\''"))).collect::<Vec<_>>().join(" ")) };
            return match crate::launch::run_command(&line, it.dir.as_deref(), it.terminal, &it.name) {
                Ok(()) => 0,
                Err(e) => fail(e),
            };
        }
    }
    let mut cmd = match sc {
        Some(sc) => shortcuts::command(&sc, extra),
        None => {
            if let Some(p) = crate::platform::find_program(name) {
                let mut c = std::process::Command::new(p);
                c.args(extra);
                c
            } else if cfg!(target_os = "macos")
                && std::process::Command::new("/usr/bin/open").args(["-Ra", name]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
            {
                // Any app by name: pls run safari
                let mut c = std::process::Command::new("/usr/bin/open");
                c.arg("-a").arg(name);
                if !extra.is_empty() {
                    c.arg("--args").args(extra);
                }
                c
            } else if let Some(p) = launcher_path(name) {
                // An app in the launcher, or any installed app by name (Start menu, .desktop).
                return match crate::launch::open(&p) {
                    Ok(()) => 0,
                    Err(e) => fail(e),
                };
            } else {
                return fail(format!("No shortcut, app or program called {name}. Make one with pls bind {name} <app | script | command>"));
            }
        }
    };
    cmd.env("PATH", crate::platform::search_path());
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => fail(format!("Couldn't start {name}: {e}")),
    }
}

// ── Everything else ─────────────────────────────────────────────────────────────────

async fn managers_cmd(o: &Opts) -> i32 {
    let ms = managers::for_this_os();
    let versions = join_all(ms.iter().map(|m| async move { if installed(*m) { m.version().await } else { None } })).await;
    let data = mcp::load();
    let paths: Vec<Vec<String>> = ms.iter().map(|m| crate::platform::find_all_programs(m.meta().program).into_iter().map(|p| p.to_string_lossy().into_owned()).collect()).collect();
    if o.json {
        let v: Vec<_> = ms
            .iter()
            .zip(&versions)
            .zip(&paths)
            .map(|((m, v), p)| json!({ "id": m.meta().id, "name": m.meta().name, "installed": installed(*m), "version": v, "path": p.first(), "others": p.get(1..).unwrap_or_default(), "system": m.meta().system, "project": m.meta().project, "search": m.meta().search }))
            .collect();
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return 0;
    }
    table(
        &ms.iter()
            .zip(&versions)
            .zip(&paths)
            .map(|((m, v), p)| {
                let hidden = data.settings.hidden_managers.iter().any(|h| h == m.meta().id);
                let unchecked = data.settings.unchecked_managers.iter().any(|h| h == m.meta().id);
                vec![
                    if installed(*m) { green("●") } else { dim("○") },
                    accent(m.meta().id),
                    m.meta().name.to_string(),
                    dim(&short(v.as_deref().unwrap_or(if installed(*m) { "" } else { "not installed" }), 40)),
                    dim(&match p.len() {
                        0 => String::new(),
                        1 => p[0].clone(),
                        n => format!("{} (+{} more on PATH)", p[0], n - 1),
                    }),
                    dim(&[m.meta().system.then_some("OS updates"), m.meta().project.then_some("projects"), hidden.then_some("hidden in Pakyard"), (unchecked && !hidden).then_some("not checked for updates")].into_iter().flatten().collect::<Vec<_>>().join(", ")),
                ]
            })
            .collect::<Vec<_>>(),
    );
    0
}

// ── Discover ────────────────────────────────────────────────────────────────────────

async fn lists(data: &Data) -> Vec<crate::catalog::Catalog> {
    crate::catalog::load(&sources::client(), data.settings.catalogs_official, &data.settings.catalogs, false).await
}

fn os_word(p: &str) -> &str {
    match p {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        "android" => "Android",
        "ios" => "iPhone",
        x => x,
    }
}

/// `pls discover`: the lists; `pls discover <list>`: its apps; `pls discover <words>`: a
/// search of every list. Apps for other systems only with --all.
async fn discover(o: &Opts) -> i32 {
    let data = mcp::load();
    let all_os = o.rest.iter().any(|a| a == "all") || o.yes;
    let words: Vec<&String> = o.rest.iter().filter(|a| *a != "all").collect();
    let cats = lists(&data).await;
    if cats.is_empty() {
        return fail("No app lists are turned on: see Settings → Discover in Pakyard");
    }
    let q = words.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ").to_lowercase();
    let list = cats.iter().flat_map(|c| c.lists.iter()).find(|l| !q.is_empty() && (l.id == q || l.name.to_lowercase() == q));
    if o.json {
        let v = match (q.is_empty(), list) {
            (true, _) => serde_json::to_value(&cats).unwrap_or_default(),
            (_, Some(l)) => serde_json::to_value(l).unwrap_or_default(),
            _ => serde_json::to_value(cats.iter().flat_map(|c| c.lists.iter().flat_map(|l| l.apps.iter())).filter(|a| a.name.to_lowercase().contains(&q) || a.description.to_lowercase().contains(&q)).collect::<Vec<_>>()).unwrap_or_default(),
        };
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return 0;
    }
    if q.is_empty() {
        for c in &cats {
            println!("{} {}", bold(&c.name), dim(&if c.official { "Pakyard's lists".to_string() } else { c.url.clone() }));
            if let Some(e) = &c.error {
                say(format!("  {} {}", yellow("!"), dim(e)));
            }
            table(
                &c.lists
                    .iter()
                    .map(|l| {
                        let here = l.apps.iter().filter(|a| a.supported).count();
                        vec![accent(&l.id), l.name.clone(), dim(&format!("{here} for this system{}", if here < l.apps.len() { format!(", {} in all", l.apps.len()) } else { String::new() }))]
                    })
                    .collect::<Vec<_>>(),
            );
        }
        say(dim("See one with pls discover <list>, search with pls discover <words>, install with pls install <app>."));
        return 0;
    }
    let apps: Vec<&crate::catalog::App> = match list {
        Some(l) => l.apps.iter().collect(),
        None => {
            let mut seen = std::collections::HashSet::new();
            cats.iter()
                .flat_map(|c| c.lists.iter().flat_map(|l| l.apps.iter()))
                .filter(|a| a.name.to_lowercase().contains(&q) || a.id.contains(&q) || a.description.to_lowercase().contains(&q))
                .filter(|a| seen.insert(a.id.clone()))
                .collect()
        }
    };
    if let Some(l) = list {
        println!("{}  {}", bold(&l.name), dim(&l.description));
    }
    let hidden = apps.iter().filter(|a| !a.supported).count();
    let rows: Vec<Vec<String>> = apps
        .iter()
        .filter(|a| all_os || a.supported)
        .map(|a| {
            let how = a.routes.iter().find(|r| r.available && r.action == "install").or_else(|| a.routes.first());
            vec![
                if a.supported { accent(&a.id) } else { dim(&a.id) },
                short(&a.description, 58),
                dim(&match how {
                    Some(r) if a.supported => r.label.clone(),
                    _ => a.platforms.iter().map(|p| os_word(p)).collect::<Vec<_>>().join(", "),
                }),
            ]
        })
        .collect();
    if rows.is_empty() {
        say(format!("Nothing{} matches {}.", if all_os { "" } else { " for this system" }, bold(&q)));
        return 1;
    }
    table(&rows);
    if hidden > 0 && !all_os {
        say(dim(&format!("{hidden} more for other systems: add all.")));
    }
    say(dim("Install one with pls install <app>."));
    0
}

/// `pls install <name>` for an app in the lists: the best way to get it here, as Discover
/// would. None when no list has it, so the package managers are searched instead.
async fn install_from_lists(o: &Opts, data: &Data, thing: &str) -> Option<i32> {
    let cats = lists(data).await;
    let t = thing.to_lowercase();
    let a = cats.iter().flat_map(|c| c.lists.iter().flat_map(|l| l.apps.iter())).find(|a| a.supported && (a.id == t || a.name.to_lowercase() == t))?;
    let routes: Vec<&crate::catalog::Route> = a.routes.iter().filter(|r| r.available).collect();
    let r = match routes.iter().find(|r| r.action == "install") {
        Some(r) => *r,
        None => {
            let link = routes.first()?;
            say(format!("{} {} comes from {}: {}", accent("›"), bold(&a.name), link.label, accent(link.url.as_deref().unwrap_or(""))));
            if !o.dry_run && std::io::stdin().is_terminal() && ask("Open it?", true) {
                let _ = tauri_plugin_opener::open_url(link.url.clone().unwrap_or_default(), None::<&str>);
            }
            return Some(0);
        }
    };
    say(dim(&format!("{} is in Discover: installing with {}", a.name, r.label)));
    if r.kind == "release" {
        return Some(install_release(o, data, &format!("https://github.com/{}", r.id)).await);
    }
    if r.kind == "repo" {
        return Some(install_release(o, data, &r.id).await);
    }
    let m = crate::catalog::manager_of(&r.kind).and_then(managers::get)?;
    let pkg = Package {
        kind: match r.kind.as_str() {
            "brew" => Some("cask".into()),
            "formula" => Some("formula".into()),
            _ => None,
        },
        ..Package::new(r.id.clone(), None)
    };
    let ok = run_pkg(o, &format!("Installing {} with {}", a.name, r.label), m, &scope(o), Change::Install, Some(&pkg)).await;
    Some(if ok { 0 } else { 1 })
}

// ── Pakyard itself ──────────────────────────────────────────────────────────────────

fn is_self(s: &str) -> bool {
    matches!(s.to_ascii_lowercase().as_str(), "pakyard" | "pls" | "self" | "slastrina/pakyard")
}

#[derive(Serialize, Deserialize, Default)]
struct SelfCheck {
    latest: String,
    checked: u64,
}

fn self_check_path() -> PathBuf {
    mcp::data_dir().join("pls-version.json")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The newest Pakyard, when it's newer than this one. Uses what the window or pls last saw
/// when that's under a day old; otherwise (or with `fresh`) asks GitHub. Respects Settings →
/// "Check for updates", except when asked directly.
async fn pakyard_newer(fresh: bool) -> Option<String> {
    if cfg!(feature = "store") {
        return None;
    }
    let data = mcp::load();
    if !fresh && !data.settings.update_check {
        return None;
    }
    let cache: SelfCheck = std::fs::read_to_string(self_check_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let day = 24 * 3600 * 1000;
    let now = now_ms();
    let known = [(cache.latest.clone(), cache.checked), (data.settings.update_latest.clone(), data.settings.update_last_check)]
        .into_iter()
        .filter(|(v, t)| !v.is_empty() && now.saturating_sub(*t) < day)
        .max_by_key(|(_, t)| *t)
        .map(|(v, _)| v);
    let latest = match known {
        Some(v) if !fresh => v,
        _ => {
            let v = updates::latest().await.ok()?;
            let _ = std::fs::write(self_check_path(), serde_json::to_vec(&SelfCheck { latest: v.clone(), checked: now }).unwrap_or_default());
            v
        }
    };
    updates::is_newer(&latest, updates::CURRENT).then_some(latest)
}

/// How this copy gets updated, in words.
fn self_route() -> &'static str {
    match updates::how() {
        "homebrew" => "Homebrew",
        "install" => "its signed release",
        "store" => "the store",
        _ => "the release page",
    }
}

/// Pakyard's release notes: what's newer than this copy, this version's, and with `--all`
/// (or a version) the ones before.
async fn changelog(o: &Opts) -> i32 {
    let list = match updates::history().await {
        Ok(l) => l,
        Err(e) => return fail(format!("Couldn't get the release notes: {e}")),
    };
    let want = o.rest.first().map(|v| v.trim_start_matches(['v', 'V']).to_string());
    let pick: Vec<_> = list
        .iter()
        .filter(|n| match want.as_deref() {
            Some("all") => true,
            Some(v) => n.version == v,
            // What's newer, and this version's own.
            None => !updates::is_newer(updates::CURRENT, &n.version),
        })
        .collect();
    if o.json {
        println!("{}", serde_json::to_string_pretty(&pick).unwrap_or_default());
        return 0;
    }
    if pick.is_empty() {
        return fail(format!("No release notes for {}", want.unwrap_or_else(|| updates::CURRENT.into())));
    }
    for n in pick {
        let tag = if updates::is_newer(&n.version, updates::CURRENT) {
            format!(" {}", accent("new"))
        } else if n.version == updates::CURRENT {
            format!(" {}", green("yours"))
        } else {
            String::new()
        };
        println!("{}{tag}  {}", bold(&format!("Pakyard {}", n.version)), dim(&n.date));
        println!("{}\n", if n.notes.is_empty() { dim("No notes for this one.") } else { n.notes.clone() });
    }
    if want.is_none() {
        say(dim("Older ones: pls changelog all · on the web: github.com/slastrina/pakyard/releases"));
    }
    0
}

async fn version_cmd(o: &Opts) -> i32 {
    let latest = if cfg!(feature = "store") { Ok(None) } else { updates::latest().await.map(Some) };
    if let Ok(Some(v)) = &latest {
        let _ = std::fs::write(self_check_path(), serde_json::to_vec(&SelfCheck { latest: v.clone(), checked: now_ms() }).unwrap_or_default());
    }
    if o.json {
        let (l, e) = match &latest {
            Ok(v) => (v.clone(), None),
            Err(e) => (None, Some(e.clone())),
        };
        let newer = l.as_deref().is_some_and(|l| updates::is_newer(l, updates::CURRENT));
        println!("{}", serde_json::to_string_pretty(&json!({ "version": updates::CURRENT, "latest": l, "newer": newer, "updateWith": updates::how(), "error": e })).unwrap_or_default());
        return 0;
    }
    println!("pls (Pakyard) {VERSION}");
    match latest {
        Ok(Some(v)) if updates::is_newer(&v, updates::CURRENT) => {
            say(format!("{} Pakyard {} is out: {}", accent("↑"), bold(&v), accent("pls update pakyard")));
        }
        Ok(Some(_)) => say(dim("✓ That's the newest.")),
        Ok(None) => {}
        Err(e) => say(dim(&format!("Couldn't check for a newer one: {e}"))),
    }
    0
}

/// Updates Pakyard: `brew upgrade` for the Homebrew cask, the signed release from GitHub for
/// a copy that updates itself, otherwise the release page.
async fn update_self(o: &Opts, check: bool) -> i32 {
    let latest = if check {
        match updates::latest().await {
            Ok(v) if updates::is_newer(&v, updates::CURRENT) => v,
            Ok(_) => {
                say(format!("{} Pakyard {} is the newest.", green("✓"), updates::CURRENT));
                return 0;
            }
            Err(e) => return fail(format!("Couldn't check for a newer Pakyard: {e}")),
        }
    } else {
        String::new()
    };
    let title = format!("Updating Pakyard {}{}", updates::CURRENT, if latest.is_empty() { String::new() } else { format!(" → {latest}") });
    match updates::how() {
        "homebrew" => {
            let ok = run_change(o, &title, Ok(exec::Cmd::new("brew", &["upgrade", "--cask", "pakyard"]))).await;
            if ok {
                0
            } else {
                1
            }
        }
        "install" => {
            if o.dry_run {
                say(format!("{} download and install Pakyard {latest} from github.com/{}", dim("would"), "slastrina/pakyard"));
                return 0;
            }
            say(format!("{} {}", accent("›"), bold(&title)));
            let code = install_self().await;
            if code == 0 {
                say(dim("  Quit and reopen Pakyard's window to start the new version."));
            }
            code
        }
        "store" => fail("This copy of Pakyard updates through its store."),
        _ => {
            say(format!("Get the new Pakyard from {}", accent(updates::RELEASES)));
            if !o.yes && std::io::stdin().is_terminal() && ask("Open the release page?", true) {
                use tauri_plugin_opener::open_url;
                let _ = open_url(updates::RELEASES, None::<&str>);
            }
            0
        }
    }
}

/// Downloads this platform's installer from Pakyard's latest release and installs it the
/// same way an app from releases is, without adding Pakyard to the tracked apps.
async fn install_self() -> i32 {
    let repo = match sources::parse("https://github.com/slastrina/pakyard") {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let data = mcp::load();
    let (release, _) = match newest(&repo, &data, &AppOptions::default()).await {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let ranked = crate::assets::rank(crate::platform::current(), &release.assets, None);
    let Some((asset, _)) = ranked.first() else { return fail(format!("Pakyard {} has nothing that installs here", release.version)) };
    let http = sources::client();
    let r = async {
        let file = crate::install::download(Out::Terminal, "pls", "pls", &http, asset, &release.assets, &repo, None).await?;
        crate::install::install(Out::Terminal, "pls", &file, "Pakyard", &Default::default()).await
    }
    .await;
    match r {
        Ok(done) if done.handed_off => {
            say(format!("{} Handed Pakyard {} to the installer: finish there.", green("✓"), release.version));
            0
        }
        Ok(_) => {
            say(format!("{} Pakyard {} installed.", green("✓"), release.version));
            0
        }
        Err(e) => fail(format!("Pakyard: {e}")),
    }
}

// ── Package sources ─────────────────────────────────────────────────────────────────

/// The managers here whose sources pls can show: the one named, or every installed one.
fn source_managers(o: &Opts) -> Result<Vec<&'static dyn Manager>, String> {
    if let Some(id) = &o.with {
        let m = managers::get(id).ok_or_else(|| format!("pls doesn't know a package manager called {id}. See pls managers"))?;
        if psrc::word(id).is_none() {
            return Err(format!("{} doesn't have sources pls can change", m.meta().name));
        }
        if !installed(m) {
            return Err(format!("{} isn't installed here", m.meta().name));
        }
        return Ok(vec![m]);
    }
    Ok(managers::for_this_os()
        .into_iter()
        .filter(|m| psrc::word(m.meta().id).is_some() && installed(*m))
        // pnpm and Yarn share npm's registries; Poetry's live in a project.
        .filter(|m| !matches!(m.meta().id, "pnpm" | "yarn") && (m.meta().id != "poetry" || o.dir.is_some()))
        .collect())
}

/// `pls sources`, `pls source add|remove`, and the Homebrew-flavoured `pls tap` / `pls untap`
/// (likewise `bucket` for Scoop, `remote` for Flatpak, `registry` for npm).
async fn source_cmd(cmd: &str, mut o: Opts) -> i32 {
    let implied = match cmd {
        "tap" | "taps" | "untap" => Some("brew"),
        "bucket" | "buckets" => Some("scoop"),
        "remote" | "remotes" => Some("flatpak"),
        "registry" | "registries" => Some("npm"),
        _ => None,
    };
    if let (Some(m), None) = (implied, &o.with) {
        o.with = Some(m.into());
    }
    let first = o.rest.first().map(|s| s.to_ascii_lowercase());
    let action = match (cmd, first.as_deref()) {
        ("untap", _) => "remove",
        (_, Some("add" | "new" | "+")) => {
            o.rest.remove(0);
            "add"
        }
        (_, Some("remove" | "rm" | "delete" | "del" | "-")) => {
            o.rest.remove(0);
            "remove"
        }
        (_, Some("list" | "ls")) => {
            o.rest.remove(0);
            "list"
        }
        (_, None) => "list",
        // `pls tap user/repo`, `pls bucket extras`: adding is what's meant.
        _ if implied.is_some() => "add",
        (_, Some(other)) => {
            say(red(&format!("✗ pls source {other}? Use add, remove or list. Like {}", psrc::example("brew"))));
            return 2;
        }
    };
    match action {
        "list" => sources_list(&o).await,
        "add" => source_add(&o).await,
        _ => source_remove(&o).await,
    }
}

async fn sources_list(o: &Opts) -> i32 {
    let ms = match source_managers(o) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    let s = scope(o);
    let all = join_all(ms.iter().map(|m| {
        let s = s.clone();
        async move { (*m, psrc::list(m.meta().id, &s).await) }
    }))
    .await;
    if o.json {
        let v: Vec<_> = all
            .iter()
            .map(|(m, r)| match r {
                Ok(l) => json!({ "manager": m.meta().id, "kind": psrc::word(m.meta().id), "sources": l }),
                Err(e) => json!({ "manager": m.meta().id, "error": e.to_string() }),
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return 0;
    }
    if all.is_empty() {
        say("None of the package managers here have sources pls can change.");
        return 0;
    }
    for (m, r) in &all {
        let word = psrc::word(m.meta().id).unwrap_or("sources");
        match r {
            Ok(l) => {
                println!("{} {}", bold(m.meta().name), dim(&format!("{word} ({})", l.len())));
                if l.is_empty() {
                    say(dim(&format!("  none added · {}", psrc::example(m.meta().id))));
                }
                table(&l.iter().map(|x| vec![accent(&x.name), dim(x.url.as_deref().filter(|u| *u != x.name).unwrap_or(""))]).collect::<Vec<_>>());
            }
            Err(e) => say(format!("{} {}: {}", yellow("!"), m.meta().name, dim(&short(&e.to_string(), 80)))),
        }
    }
    say(dim("Add one with pls source add <name> [url] (--brew, --apt, --flatpak… to say which)."));
    0
}

async fn source_add(o: &Opts) -> i32 {
    let Some(spec) = o.rest.first().cloned() else {
        say(red("✗ Add what? Like pls source add user/repo, ppa:user/name, flathub, or @scope <url>"));
        return 2;
    };
    let url = o.rest.get(1).cloned();
    if o.rest.len() > 2 {
        say(red("✗ A source is a name and maybe a link. Put a deb line in quotes."));
        return 2;
    }
    let id = match &o.with {
        Some(w) => w.clone(),
        None => {
            let here: Vec<&str> = managers::for_this_os().into_iter().filter(|m| psrc::word(m.meta().id).is_some() && installed(*m) && !matches!(m.meta().id, "pnpm" | "yarn")).map(|m| m.meta().id).collect();
            match psrc::guess(&spec, url.as_deref(), &here) {
                Some(id) => id.to_string(),
                None => {
                    say(format!("{} Which package manager is {} for?", red("✗"), bold(&spec)));
                    if !here.is_empty() {
                        say(dim(&format!("Say with one of: {}", here.iter().map(|m| format!("--{m}")).collect::<Vec<_>>().join(" "))));
                    }
                    return 2;
                }
            }
        }
    };
    let ms = match source_managers(&Opts { with: Some(id.clone()), dir: o.dir.clone(), ..Default::default() }) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    let m = ms[0];
    let word = psrc::word(&id).unwrap_or("sources");
    let title = format!("Adding {spec} to {}'s {word}", m.meta().name);
    let cmd = psrc::add(&id, &scope(o), &spec, url.as_deref()).await;
    if run_change(o, &title, cmd).await {
        if !o.dry_run && id == "apt" {
            say(dim("Run pls update --apt to read the new repository's packages."));
        }
        0
    } else {
        1
    }
}

async fn source_remove(o: &Opts) -> i32 {
    let Some(name) = o.rest.first().cloned() else {
        say(red("✗ Remove which? See pls sources"));
        return 2;
    };
    let s = scope(o);
    // Without a manager named, find whichever one has a source by that name.
    let id = match &o.with {
        Some(w) => w.clone(),
        None => {
            let ms = match source_managers(o) {
                Ok(m) => m,
                Err(e) => return fail(e),
            };
            let all = join_all(ms.iter().map(|m| {
                let s = s.clone();
                async move { (*m, psrc::list(m.meta().id, &s).await.unwrap_or_default()) }
            }))
            .await;
            let hits: Vec<_> = all
                .into_iter()
                .filter(|(_, l)| l.iter().any(|x| x.name.eq_ignore_ascii_case(&name) || x.url.as_deref() == Some(name.as_str())))
                .map(|(m, _)| m)
                .collect();
            match choose(&format!("{} is a source in more than one place", bold(&name)), &hits, |m| m.meta().name.to_string(), o) {
                Some(m) => m.meta().id.to_string(),
                None => {
                    if let Some(id) = psrc::guess(&name, None, &ms.iter().map(|m| m.meta().id).collect::<Vec<_>>()) {
                        id.to_string()
                    } else {
                        return fail(format!("No package manager here has a source called {name}. See pls sources"));
                    }
                }
            }
        }
    };
    let Some(m) = managers::get(&id) else { return fail(format!("pls doesn't know a package manager called {id}")) };
    if !o.yes && !o.dry_run && !ask(&format!("Remove {} from {}'s {}?", bold(&name), m.meta().name, psrc::word(&id).unwrap_or("sources")), true) {
        return 1;
    }
    let cmd = psrc::remove(&id, &s, &name).await;
    if run_change(o, &format!("Removing {name} from {}", m.meta().name), cmd).await {
        0
    } else {
        1
    }
}

fn open_window() -> i32 {
    let r = if cfg!(target_os = "macos") {
        std::process::Command::new("/usr/bin/open").args(["-b", "com.iokig.pakyard"]).status().map(|s| s.success())
    } else {
        std::env::current_exe().and_then(|exe| std::process::Command::new(exe).spawn()).map(|_| true)
    };
    match r {
        Ok(true) => 0,
        _ => fail("Couldn't open Pakyard"),
    }
}

fn completions(o: &Opts) -> i32 {
    const CMDS: &str = "install uninstall update outdated search list info track untrack hold unhold back history cleanup setup run bind unbind shortcuts sources source tap untap discover managers open completions help version changelog thanks";
    const MGRS: &str = "brew mas winget choco scoop apt dnf pacman flatpak snap npm pnpm yarn pip pipx poetry uv cargo gem softwareupdate windowsupdate msstore fwupd";
    let opts = format!("--with --dir --system --pre --dry-run --yes --json --cask --formula --dev {}", MGRS.split(' ').map(|m| format!("--{m}")).collect::<Vec<_>>().join(" "));
    let shell = o.rest.first().map(String::as_str).unwrap_or("");
    let script = match shell {
        "zsh" => format!(
            r#"#compdef pls
_pls() {{
  local -a cmds; cmds=({CMDS})
  if (( CURRENT == 2 )); then compadd -- $cmds; return; fi
  case $words[CURRENT-1] in
    --with|-w) compadd -- {MGRS}; return;;
    --dir|-C) _files -/; return;;
  esac
  case $words[2] in
    run|unbind) (( CURRENT == 3 )) && compadd -- ${{(f)"$(pls _names 2>/dev/null)"}} || _files;;
    bind) _files;;
    completions) compadd zsh bash fish powershell;;
    source|sources) (( CURRENT == 3 )) && compadd add remove list || compadd -- {opts};;
    *) compadd -- {opts};;
  esac
}}
compdef _pls pls
"#
        ),
        "bash" => format!(
            r#"_pls() {{
  local cur=${{COMP_WORDS[COMP_CWORD]}} prev=${{COMP_WORDS[COMP_CWORD-1]}}
  if [ "$COMP_CWORD" -eq 1 ]; then COMPREPLY=($(compgen -W "{CMDS}" -- "$cur")); return; fi
  case "$prev" in
    --with|-w) COMPREPLY=($(compgen -W "{MGRS}" -- "$cur")); return;;
    --dir|-C) COMPREPLY=($(compgen -d -- "$cur")); return;;
  esac
  case "${{COMP_WORDS[1]}}" in
    run|unbind) [ "$COMP_CWORD" -eq 2 ] && COMPREPLY=($(compgen -W "$(pls _names 2>/dev/null)" -- "$cur")) || COMPREPLY=($(compgen -f -- "$cur"));;
    bind) COMPREPLY=($(compgen -f -- "$cur"));;
    completions) COMPREPLY=($(compgen -W "zsh bash fish powershell" -- "$cur"));;
    source|sources) [ "$COMP_CWORD" -eq 2 ] && COMPREPLY=($(compgen -W "add remove list" -- "$cur")) || COMPREPLY=($(compgen -W "{opts}" -- "$cur"));;
    *) COMPREPLY=($(compgen -W "{opts}" -- "$cur"));;
  esac
}}
complete -F _pls pls
"#
        ),
        "fish" => {
            let mut s = String::from("complete -c pls -f\n");
            s.push_str(&format!("complete -c pls -n __fish_use_subcommand -a '{CMDS}'\n"));
            s.push_str(&format!("complete -c pls -l with -s w -x -a '{MGRS}'\n"));
            s.push_str("complete -c pls -l dir -s C -x -a '(__fish_complete_directories)'\n");
            s.push_str("complete -c pls -n '__fish_seen_subcommand_from run unbind' -a '(pls _names 2>/dev/null)'\n");
            s.push_str("complete -c pls -n '__fish_seen_subcommand_from completions' -a 'zsh bash fish powershell'\n");
            s.push_str("complete -c pls -n '__fish_seen_subcommand_from source sources' -a 'add remove list'\n");
            for f in ["system", "pre", "dry-run", "yes", "json", "here", "cask", "formula", "dev"].into_iter().chain(MGRS.split(' ')) {
                s.push_str(&format!("complete -c pls -l {f}\n"));
            }
            s
        }
        "powershell" | "pwsh" => format!(
            r#"Register-ArgumentCompleter -Native -CommandName pls -ScriptBlock {{
  param($word, $ast, $cursor)
  $parts = $ast.CommandElements | ForEach-Object {{ $_.ToString() }}
  $list = if ($parts.Count -le 2 -and -not $ast.ToString().EndsWith(' ')) {{ '{CMDS}'.Split(' ') }}
    elseif ($parts[-1] -in '--with','-w' -or $parts[-2] -in '--with','-w') {{ '{MGRS}'.Split(' ') }}
    elseif ($parts[1] -in 'run','unbind') {{ pls _names }}
    elseif ($parts[1] -in 'source','sources' -and $parts.Count -le 3) {{ 'add','remove','list' }}
    else {{ '{opts}'.Split(' ') }}
  $list | Where-Object {{ $_ -like "$word*" }} | ForEach-Object {{ [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_) }}
}}
"#
        ),
        _ => {
            say("pls completions <zsh | bash | fish | powershell>");
            say(dim("  zsh:        pls completions zsh > \"${fpath[1]}/_pls\""));
            say(dim("  bash:       echo 'eval \"$(pls completions bash)\"' >> ~/.bashrc"));
            say(dim("  fish:       pls completions fish > ~/.config/fish/completions/pls.fish"));
            say(dim("  PowerShell: pls completions powershell >> $PROFILE"));
            return 2;
        }
    };
    print!("{script}");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_repos_from_packages() {
        for r in ["localsend/localsend", "https://github.com/a/b", "github.com/a/b", "codeberg.org/x/y", "gitlab.com/g/sub/p", "git@github.com:a/b.git"] {
            assert!(is_repo(r), "{r}");
        }
        for p in ["ripgrep", "@angular/cli", "homebrew/cask/firefox", "user/tap/formula", "python3.12", "Microsoft.PowerToys"] {
            assert!(!is_repo(p), "{p}");
        }
    }

    #[test]
    fn exact_matches() {
        let p = |id: &str| Package::new(id, None);
        assert!(matches(&p("ripgrep"), "RipGrep"));
        assert!(matches(&p("Microsoft.PowerToys"), "powertoys"));
        assert!(matches(&p("homebrew/cask/firefox"), "firefox"));
        assert!(!matches(&p("ripgrep-all"), "ripgrep"));
        assert!(!matches(&p("@vscode/ripgrep"), "ripgrep"));
    }

    #[test]
    fn manager_flags() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let o = parse(&a(&["firefox", "--cask"])).unwrap();
        assert_eq!((o.with.as_deref(), o.kind.as_deref()), (Some("brew"), Some("cask")));
        let o = parse(&a(&["--chocolatey", "git"])).unwrap();
        assert_eq!(o.with.as_deref(), Some("choco"));
        assert_eq!(parse(&a(&["bat", "--cargo"])).unwrap().with.as_deref(), Some("cargo"));
        assert!(parse(&a(&["--brew", "--npm", "x"])).is_err());
        assert!(parse(&a(&["--brew", "--with", "brew", "x"])).is_ok());
        let o = parse(&a(&["vitest", "-D"])).unwrap();
        assert_eq!(o.kind.as_deref(), Some("dev"));
        assert!(o.dir.is_some());
    }

    #[test]
    fn options() {
        let o = parse(&["--with".into(), "Brew".into(), "-y".into(), "jq".into(), "--json".into()]).unwrap();
        assert_eq!(o.with.as_deref(), Some("brew"));
        assert!(o.yes && o.json);
        assert_eq!(o.rest, vec!["jq"]);
        assert!(parse(&["--bogus".into()]).is_err());
        let o = parse(&["deploy".into(), "--".into(), "--flag".into()]).unwrap();
        assert_eq!(o.rest, vec!["deploy", "--flag"]);
    }
}

// ── Putting pls on the PATH ─────────────────────────────────────────────────────────

/// Settings → Command line: a tiny launcher script named `pls` (or a name the user picks
/// when something else is already called pls) that runs `pakyard pls "$@"`.
pub mod setup {
    use serde::{Deserialize, Serialize};
    use std::path::{Path, PathBuf};

    const MARK: &str = "Pakyard's command line";

    #[derive(Serialize, Deserialize, Default, Clone)]
    #[serde(rename_all = "camelCase")]
    struct Saved {
        name: String,
        path: String,
    }

    fn saved_path() -> PathBuf {
        crate::agents::mcp::data_dir().join("pls.json")
    }

    fn saved() -> Option<Saved> {
        std::fs::read_to_string(saved_path()).ok().and_then(|s| serde_json::from_str(&s).ok())
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Status {
        /// Installed: the name and where the launcher is.
        pub name: Option<String>,
        pub path: Option<String>,
        /// Something else already answers to this name (another tool called pls).
        pub conflict: Option<String>,
        /// The folder the launcher would go in isn't on the PATH, so the shell needs telling.
        pub path_hint: Option<String>,
        pub available: bool,
    }

    fn exe() -> String {
        let p = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok().or(Some(p))).unwrap_or_default();
        p.to_string_lossy().trim_start_matches(r"\\?\").to_string()
    }

    fn file_name(name: &str) -> String {
        if cfg!(windows) {
            format!("{name}.cmd")
        } else {
            name.to_string()
        }
    }

    fn ours(p: &Path) -> bool {
        std::fs::read_to_string(p).is_ok_and(|s| s.contains(MARK))
    }

    fn path_dirs() -> Vec<PathBuf> {
        let sep = if cfg!(windows) { ';' } else { ':' };
        let mut v: Vec<PathBuf> = std::env::var("PATH").unwrap_or_default().split(sep).map(PathBuf::from).collect();
        v.extend(crate::platform::search_path().split(sep).map(PathBuf::from));
        v
    }

    fn writable(d: &Path) -> bool {
        let probe = d.join(format!(".pakyard-{}", std::process::id()));
        let ok = std::fs::write(&probe, b"").is_ok();
        let _ = std::fs::remove_file(probe);
        ok
    }

    /// Where the launcher goes, and whether that folder is on the PATH already.
    fn target_dir() -> (PathBuf, bool) {
        let home = PathBuf::from(crate::platform::home_dir().unwrap_or_default());
        if cfg!(windows) {
            let base = dirs::data_local_dir().unwrap_or(home.clone()).join("Pakyard").join("bin");
            let on = path_dirs().iter().any(|d| d == &base);
            return (base, on);
        }
        let on_path = path_dirs();
        let candidates = [PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin"), home.join(".local/bin"), home.join("bin")];
        for c in &candidates {
            if c.is_dir() && on_path.contains(c) && writable(c) {
                return (c.clone(), true);
            }
        }
        (home.join(".local/bin"), false)
    }

    /// Another program answering to `name`, if it isn't our launcher.
    fn conflict(name: &str) -> Option<String> {
        let found = which::which_in(name, Some(path_dirs().iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>().join(if cfg!(windows) { ";" } else { ":" })), ".").ok()?;
        (!ours(&found)).then(|| found.to_string_lossy().to_string())
    }

    pub fn status(name: &str) -> Status {
        let s = saved().filter(|s| Path::new(&s.path).exists());
        let (dir, on) = target_dir();
        Status {
            name: s.as_ref().map(|s| s.name.clone()),
            path: s.as_ref().map(|s| s.path.clone()),
            conflict: if s.as_ref().is_some_and(|s| s.name == name) { None } else { conflict(name) },
            path_hint: (!on).then(|| hint(&dir)),
            available: !cfg!(feature = "store"),
        }
    }

    fn hint(dir: &Path) -> String {
        if cfg!(windows) {
            "Open a new terminal window to use it.".into()
        } else {
            format!("Add {} to your PATH: echo 'export PATH=\"{}:$PATH\"' >> ~/.zshrc", dir.display(), dir.display())
        }
    }

    pub fn install(name: &str) -> Result<Status, String> {
        crate::shortcuts::valid_name(name).map_err(|e| e.to_string())?;
        if let Some(other) = conflict(name) {
            return Err(format!("{other} is already called {name}. Pick another name, like please or pak."));
        }
        if let Some(old) = saved() {
            if old.name != name && ours(Path::new(&old.path)) {
                let _ = std::fs::remove_file(&old.path);
            }
        }
        let (dir, on) = target_dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
        let file = dir.join(file_name(name));
        write_launcher(&file)?;
        if cfg!(windows) && !on {
            add_to_user_path(&dir)?;
        }
        let s = Saved { name: name.into(), path: file.to_string_lossy().to_string() };
        let _ = std::fs::create_dir_all(crate::agents::mcp::data_dir());
        std::fs::write(saved_path(), serde_json::to_vec_pretty(&s).unwrap_or_default()).map_err(|e| e.to_string())?;
        Ok(status(name))
    }

    fn write_launcher(file: &Path) -> Result<(), String> {
        let exe = exe();
        let text = if cfg!(windows) {
            format!("@echo off\r\nrem {MARK} (pls). Remove it in Pakyard: Settings, Command line.\r\n\"{exe}\" pls %*\r\nexit /b %errorlevel%\r\n")
        } else {
            format!("#!/bin/sh\n# {MARK} (pls). Remove it in Pakyard: Settings → Command line.\nexec \"{}\" pls \"$@\"\n", exe.replace('"', "\\\""))
        };
        std::fs::write(file, text).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    #[cfg(windows)]
    fn add_to_user_path(dir: &Path) -> Result<(), String> {
        let d = dir.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$p=[Environment]::GetEnvironmentVariable('Path','User'); if (-not ($p -split ';' -contains '{d}')) {{ [Environment]::SetEnvironmentVariable('Path', (($p.TrimEnd(';')) + ';{d}').TrimStart(';'), 'User') }}"
        );
        use std::os::windows::process::CommandExt;
        let ok = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(0x0800_0000)
            .status()
            .map_err(|e| e.to_string())?;
        if ok.success() {
            Ok(())
        } else {
            Err("Couldn't add Pakyard to your PATH".into())
        }
    }

    #[cfg(not(windows))]
    fn add_to_user_path(_: &Path) -> Result<(), String> {
        Ok(())
    }

    pub fn remove() -> Result<(), String> {
        if let Some(s) = saved() {
            let p = Path::new(&s.path);
            if ours(p) {
                std::fs::remove_file(p).map_err(|e| format!("Couldn't remove {}: {e}", p.display()))?;
            }
        }
        let _ = std::fs::remove_file(saved_path());
        Ok(())
    }

    /// At launch: point an installed launcher at this copy of Pakyard (it may have moved, or
    /// been updated into a new place). Release builds only.
    pub fn refresh() {
        if cfg!(debug_assertions) {
            return;
        }
        if let Some(s) = saved() {
            let p = Path::new(&s.path);
            let want = exe();
            if ours(p) && !std::fs::read_to_string(p).unwrap_or_default().contains(&want) {
                let _ = write_launcher(p);
            }
        }
    }
}
