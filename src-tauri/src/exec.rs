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
    pub fn elevated(mut self) -> Cmd {
        self.elevate = true;
        self
    }
    /// What the user would type, for the log.
    pub fn display(&self) -> String {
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
            let quote = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
            let line = std::iter::once(program.to_string_lossy().to_string())
                .chain(self.args.iter().cloned())
                .map(|a| quote(&a))
                .collect::<Vec<_>>()
                .join(" ");
            let script = format!(
                "do shell script \"{} 2>&1\" with administrator privileges",
                line.replace('\\', "\\\\").replace('"', "\\\"")
            );
            let mut c = Command::new("/usr/bin/osascript");
            c.args(["-e", &script]);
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

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskEvent {
    pub task: String,
    pub line: Option<String>,
    pub done: bool,
    pub ok: bool,
}

/// Run a change (install, upgrade, …), sending each output line to the window as a
/// `task` event so the log can follow along.
pub async fn stream(out: Out<'_>, task: &str, cmd: &Cmd) -> Result<()> {
    let app = match out {
        Out::Window(app) => app,
        Out::Terminal => return run_in_terminal(cmd).await,
    };
    let send = |line: Option<String>, done: bool, ok: bool| {
        let _ = app.emit("task", TaskEvent { task: task.to_string(), line, done, ok });
    };
    send(Some(format!("$ {}", cmd.display())), false, true);
    if cmd.elevate && cfg!(windows) {
        send(Some("Waiting for you to approve the administrator prompt…".into()), false, true);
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
    let pump = |reader: Option<BufReader<_>>| {
        let app = app.clone();
        let task = task.to_string();
        async move {
            if let Some(r) = reader {
                let mut lines = r.lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let _ = app.emit("task", TaskEvent { task: task.clone(), line: Some(line), done: false, ok: true });
                }
            }
        }
    };
    tokio::join!(pump(stdout), pump_err(app, task, stderr));
    let status = child.wait().await?;
    let ok = status.success();
    send(
        Some(if ok { "Done.".into() } else { format!("Exited with code {}", status.code().unwrap_or(-1)) }),
        true,
        ok,
    );
    if ok {
        Ok(())
    } else {
        bail!("{} failed", cmd.display())
    }
}

/// `pls`: the package manager talks to the terminal directly (its own progress bars,
/// prompts and colours), and its exit status decides success.
async fn run_in_terminal(cmd: &Cmd) -> Result<()> {
    eprintln!("\x1b[2m$ {}\x1b[0m", cmd.display());
    let mut c = cmd.command_for(true)?;
    c.env_remove("NO_COLOR").env_remove("HOMEBREW_NO_COLOR");
    c.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    let status = c.status().await?;
    if status.success() {
        Ok(())
    } else {
        bail!("{} exited with code {}", cmd.program, status.code().unwrap_or(-1))
    }
}

async fn pump_err(app: &AppHandle, task: &str, reader: Option<BufReader<tokio::process::ChildStderr>>) {
    if let Some(r) = reader {
        let mut lines = r.lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let _ = app.emit("task", TaskEvent { task: task.to_string(), line: Some(line), done: false, ok: true });
        }
    }
}
