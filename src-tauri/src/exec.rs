//! Running package-manager commands: quietly for reads, streamed line by line for changes.

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::path::PathBuf;
use std::process::Stdio;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[derive(Debug, Clone, Default)]
pub struct Cmd {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Needs administrator rights (apt, dnf, choco, …).
    pub elevate: bool,
    /// What the log shows instead of the command, when that would only confuse.
    pub label: Option<String>,
}

impl Cmd {
    pub fn new(program: &str, args: &[&str]) -> Cmd {
        Cmd { program: program.into(), args: args.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }
    pub fn arg(mut self, a: impl Into<String>) -> Cmd {
        self.args.push(a.into());
        self
    }
    pub fn args_if(mut self, cond: bool, a: &[&str]) -> Cmd {
        if cond {
            self.args.extend(a.iter().map(|s| s.to_string()));
        }
        self
    }
    pub fn cwd(mut self, dir: Option<&PathBuf>) -> Cmd {
        self.cwd = dir.cloned();
        self
    }
    pub fn labelled(mut self, l: impl Into<String>) -> Cmd {
        self.label = Some(l.into());
        self
    }
    pub fn elevated(mut self) -> Cmd {
        self.elevate = true;
        self
    }
    /// What the user would type, for the log.
    pub fn display(&self) -> String {
        if let Some(l) = &self.label {
            return l.clone();
        }
        let mut s = self.program.clone();
        for a in &self.args {
            if a.contains(' ') {
                s.push_str(&format!(" \"{a}\""));
            } else {
                s.push(' ');
                s.push_str(a);
            }
        }
        s
    }

    fn command(&self) -> Result<Command> {
        self.command_for(false)
    }

    /// `terminal`: run from `pls` in a terminal, where sudo can ask for the password itself.
    fn command_for(&self, terminal: bool) -> Result<Command> {
        let program = crate::platform::find_program(&self.program)
            .ok_or_else(|| anyhow!("{} isn't installed (or isn't on the PATH)", self.program))?;

        #[cfg(unix)]
        if terminal && self.elevate && !is_root() {
            let mut c = Command::new("sudo");
            c.arg(&program).args(&self.args);
            return Ok(self.finish(c, true));
        }

        #[cfg(target_os = "linux")]
        let cmd = if self.elevate && !is_root() {
            let pkexec = crate::platform::find_program("pkexec")
                .ok_or_else(|| anyhow!("This needs administrator rights, and pkexec isn't installed"))?;
            let mut c = Command::new(pkexec);
            c.arg(&program);
            c.args(&self.args);
            c
        } else {
            let mut c = Command::new(&program);
            c.args(&self.args);
            c
        };

        #[cfg(windows)]
        let cmd = if self.elevate {
            // Start-Process -Verb RunAs shows the UAC prompt; its output goes to its own window.
            let quoted: Vec<String> = self.args.iter().map(|a| format!("'{}'", a.replace('\'', "''"))).collect();
            let script = format!(
                "$p = Start-Process -FilePath '{}' -ArgumentList {} -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
                program.display().to_string().replace('\'', "''"),
                if quoted.is_empty() { "@()".to_string() } else { quoted.join(",") }
            );
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
            c
        } else {
            let mut c = Command::new(&program);
            c.args(&self.args);
            c
        };

        // macOS: the standard administrator password prompt, through AppleScript.
        #[cfg(target_os = "macos")]
        let cmd = if self.elevate {
            let mut c = Command::new("/usr/bin/osascript");
            c.args(["-e", &admin_script(&program.to_string_lossy(), &self.args, &whoami())]);
            c
        } else {
            let mut c = Command::new(&program);
            c.args(&self.args);
            c
        };

        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        let cmd = {
            let mut c = Command::new(&program);
            c.args(&self.args);
            c
        };

        Ok(self.finish(cmd, terminal))
    }

    fn finish(&self, mut cmd: Command, terminal: bool) -> Command {
        cmd.env("PATH", crate::platform::search_path())
            .env("NO_COLOR", "1")
            .env("HOMEBREW_NO_COLOR", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .env("NPM_CONFIG_FUND", "false")
            .env("NPM_CONFIG_UPDATE_NOTIFIER", "false")
            .env("PIP_DISABLE_PIP_VERSION_CHECK", "1")
            .env("DEBIAN_FRONTEND", "noninteractive")
            .stdin(if terminal { Stdio::inherit() } else { Stdio::null() })
            .kill_on_drop(true);
        if let Some(dir) = &self.cwd {
            cmd.current_dir(dir);
        }
        #[cfg(windows)]
        if !terminal {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd
    }
}

/// What sudo tells a program about who's asking. mas won't run as root without it: it hands
/// removed apps to that person's Trash and uses their App Store account.
#[cfg(target_os = "macos")]
fn whoami() -> Vec<(&'static str, String)> {
    use std::os::unix::fs::MetadataExt;
    let home = std::env::var("HOME").unwrap_or_default();
    let mut v = vec![];
    if let Ok(m) = std::fs::metadata(&home) {
        v.push(("SUDO_UID", m.uid().to_string()));
        v.push(("SUDO_GID", m.gid().to_string()));
    }
    if let Ok(u) = std::env::var("USER") {
        v.push(("SUDO_USER", u));
    }
    v.push(("HOME", home));
    v
}

#[cfg(target_os = "macos")]
fn admin_script(program: &str, args: &[String], env: &[(&str, String)]) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    let line = std::iter::once("/usr/bin/env".to_string())
        .chain(env.iter().map(|(k, v)| quote(&format!("{k}={v}"))))
        .chain(std::iter::once(quote(program)))
        .chain(args.iter().map(|a| quote(a)))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "do shell script \"{} 2>&1\" with administrator privileges without altering line endings",
        line.replace('\\', "\\\\").replace('"', "\\\"")
    )
}

#[cfg(unix)]
fn is_root() -> bool {
    std::env::var("USER").map(|u| u == "root").unwrap_or(false)
}

/// Where a change reports to: the window's activity drawer, or the terminal `pls` runs in.
#[derive(Clone, Copy)]
pub enum Out<'a> {
    Window(&'a AppHandle),
    Terminal,
}

pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
    /// Stdout, or an error made from stderr when the command failed.
    pub fn stdout_or_err(self) -> Result<String> {
        if self.ok() {
            Ok(self.stdout)
        } else {
            bail!("{}", first_lines(if self.stderr.trim().is_empty() { &self.stdout } else { &self.stderr }))
        }
    }
}

fn first_lines(s: &str) -> String {
    s.lines().filter(|l| !l.trim().is_empty()).take(6).collect::<Vec<_>>().join("\n")
}

/// Run and capture everything (for listing and searching).
pub async fn capture(cmd: &Cmd) -> Result<Output> {
    let out = tokio::time::timeout(std::time::Duration::from_secs(300), cmd.command()?.output())
        .await
        .map_err(|_| anyhow!("{} took too long", cmd.display()))??;
    Ok(Output {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskEvent {
    pub task: String,
    pub line: Option<String>,
    pub done: bool,
    pub ok: bool,
    /// Finished without an error, but it didn't do what it was asked (nothing changed).
    pub warn: bool,
}

/// What a streamed change did: its exit status and every line it printed (for the manager to
/// read: a suggested retry, a warning that exit code 0 hides).
pub struct Ran {
    pub ok: bool,
    pub code: Option<i32>,
    pub lines: Vec<String>,
}

/// The first log line: the command, and which copy of the program runs it.
fn headline(cmd: &Cmd) -> String {
    let path = crate::platform::find_program(&cmd.program).map(|p| p.to_string_lossy().into_owned());
    let home = std::env::var("HOME").unwrap_or_default();
    match path {
        Some(p) if p != cmd.program => {
            let p = if !home.is_empty() && p.starts_with(&home) { format!("~{}", &p[home.len()..]) } else { p };
            format!("$ {}   ({p})", cmd.display())
        }
        _ => format!("$ {}", cmd.display()),
    }
}

/// Send the last line of a task and mark it finished.
pub fn finish(out: Out<'_>, task: &str, line: String, ok: bool, warn: bool) {
    match out {
        Out::Window(app) => {
            let _ = app.emit("task", TaskEvent { task: task.to_string(), line: Some(line), done: true, ok, warn });
        }
        Out::Terminal => {}
    }
}

/// Run a change (install, upgrade, …), sending each output line to the window as a
/// `task` event so the log can follow along.
pub async fn stream(out: Out<'_>, task: &str, cmd: &Cmd) -> Result<()> {
    let r = stream_lines(out, task, cmd, false).await?;
    if let Out::Window(_) = out {
        finish(out, task, if r.ok { "Done.".into() } else { format!("Exited with code {}", r.code.unwrap_or(-1)) }, r.ok, false);
    }
    if r.ok {
        Ok(())
    } else {
        bail!("{} failed", cmd.display())
    }
}

/// Like `stream`, but leaves the task open (the caller checks what happened and finishes
/// it) and hands back what the command printed. In the terminal `tee` keeps a copy of
/// stderr while still showing it.
pub async fn stream_lines(out: Out<'_>, task: &str, cmd: &Cmd, tee: bool) -> Result<Ran> {
    let app = match out {
        Out::Window(app) => app,
        Out::Terminal => return run_in_terminal(cmd, tee).await,
    };
    let send = |line: Option<String>, done: bool, ok: bool| {
        let _ = app.emit("task", TaskEvent { task: task.to_string(), line, done, ok, warn: false });
    };
    send(Some(headline(cmd)), false, true);
    if cmd.elevate && cfg!(windows) {
        send(Some("Waiting for you to approve the administrator prompt…".into()), false, true);
    }
    if cmd.elevate && cfg!(target_os = "macos") {
        send(Some("macOS asks for your password. What it does shows here once it's finished.".into()), false, true);
    }
    let mut child = match cmd.command().and_then(|mut c| {
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        c.spawn().map_err(Into::into)
    }) {
        Ok(c) => c,
        Err(e) => {
            send(Some(e.to_string()), true, false);
            return Err(e);
        }
    };
    let stdout = child.stdout.take().map(BufReader::new);
    let stderr = child.stderr.take().map(BufReader::new);
    let (mut a, b) = tokio::join!(pump(app, task, stdout), pump(app, task, stderr));
    a.extend(b);
    let status = child.wait().await?;
    Ok(Ran { ok: status.success(), code: status.code(), lines: a })
}

async fn pump<R: tokio::io::AsyncRead + Unpin>(app: &AppHandle, task: &str, reader: Option<BufReader<R>>) -> Vec<String> {
    let mut kept = vec![];
    if let Some(r) = reader {
        let mut lines = r.lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let _ = app.emit("task", TaskEvent { task: task.to_string(), line: Some(line.clone()), done: false, ok: true, warn: false });
            kept.push(line);
        }
    }
    kept
}

/// `pls`: the package manager talks to the terminal directly (its own progress bars,
/// prompts and colours), and its exit status decides success. With `tee`, stderr passes
/// through Pakyard so it can be read afterwards (colour kept where the tool allows it).
async fn run_in_terminal(cmd: &Cmd, tee: bool) -> Result<Ran> {
    eprintln!("\x1b[2m{}\x1b[0m", headline(cmd));
    let mut c = cmd.command_for(true)?;
    c.env_remove("NO_COLOR").env_remove("HOMEBREW_NO_COLOR");
    c.stdout(Stdio::inherit());
    if !tee {
        c.stderr(Stdio::inherit());
        let status = c.status().await?;
        return Ok(Ran { ok: status.success(), code: status.code(), lines: vec![] });
    }
    c.env("CARGO_TERM_COLOR", "always").stderr(Stdio::piped());
    let mut child = c.spawn()?;
    let mut kept = vec![];
    if let Some(err) = child.stderr.take() {
        let mut lines = BufReader::new(err).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            eprintln!("{line}");
            kept.push(strip_ansi(&line));
        }
    }
    let status = child.wait().await?;
    Ok(Ran { ok: status.success(), code: status.code(), lines: kept })
}

/// Drop terminal colour codes from a line.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' && it.peek() == Some(&'[') {
            it.next();
            for d in it.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// Without the password part, the script runs the program with its arguments and the
    /// person's ids intact, one line per line.
    #[test]
    fn admin_script_keeps_arguments_and_ids() {
        let args = ["-c", r#"printf '%s|%s\n' "$SUDO_UID" "$1"; echo "it's $2""#, "sh", r#"a "b" \c"#, "$HOME"].map(String::from);
        let script = admin_script("/bin/sh", &args, &whoami());
        assert!(script.contains(" with administrator privileges "));
        let plain = script.replace(" with administrator privileges", "");
        let out = std::process::Command::new("/usr/bin/osascript").args(["-e", &plain]).output().unwrap();
        let uid = String::from_utf8(std::process::Command::new("id").arg("-u").output().unwrap().stdout).unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), format!("{}|a \"b\" \\c\nit's $HOME", uid.trim()), "{}", String::from_utf8_lossy(&out.stderr));
    }
}
