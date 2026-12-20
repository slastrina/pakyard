//! Sending Pakyard's notifications to a Rattleboard: the one on this computer (found by
//! itself; its `rattleboard --notify` needs no key) or another one on the network (its pair
//! link from Rattleboard → Settings → API server). Settings choose the desktop, the board or
//! both; when the board can't be reached the desktop gets the notification instead, so
//! nothing is missed. The key stays in Pakyard's settings like its other tokens, and is never
//! exported, logged or put in an error.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::Duration;

const DEFAULT_PORT: u16 = 7070;
const KEY_HEADER: &str = "X-Vestaboard-Local-Api-Key";
const RB_IDENTIFIER: &str = "io.github.slastrina.rattleboard";
const SOURCE: &str = "Pakyard";
const SECONDS: u64 = 30;
/// Orange, Pakyard's colour, as a board tile.
const CHIP: &str = "{64}";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Board {
    /// "off", "local" (this computer) or "network"
    pub mode: String,
    /// The board's API, for "network" (and "local" with a key): "http://192.168.1.20:7070"
    pub url: String,
    pub name: String,
    pub key: Option<String>,
}

impl Board {
    pub fn on(&self) -> bool {
        self.mode == "local" || self.mode == "network"
    }
}

/// The last thing that happened, for Settings: (when, in ms since 1970, and what).
static STATUS: Mutex<Option<(u64, String)>> = Mutex::new(None);

pub fn status() -> Option<(u64, String)> {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_status(s: String) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, s));
}

// ── Where the board is ──────────────────────────────────────────────────────────────

/// `rattleboard://pair?v=2&url=…&key=…&name=…` → (url, key, name). Errors never repeat the key.
pub fn parse_pair(link: &str) -> Result<(String, String, String), String> {
    let u = url::Url::parse(link.trim()).map_err(|_| "That isn't a pair link. Copy it from Rattleboard → Settings → API server.".to_string())?;
    if u.scheme() != "rattleboard" || u.host_str() != Some("pair") {
        return Err("Pair links start with rattleboard://pair".into());
    }
    let q = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let url = normalize_url(&q("url").ok_or("The pair link has no address")?)?;
    let key = q("key").map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).ok_or("The pair link has no key")?;
    let name = q("name").map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Rattleboard".into());
    Ok((url, key, name))
}

/// "192.168.1.20", "tv.local:7070" or "http://tv.local:7070/" → "http://tv.local:7070".
pub fn normalize_url(addr: &str) -> Result<String, String> {
    let a = addr.trim().trim_end_matches('/');
    if a.is_empty() {
        return Err("Enter the board's address, like 192.168.1.20:7070".into());
    }
    let full = if a.contains("://") { a.to_string() } else { format!("http://{a}") };
    let u = url::Url::parse(&full).map_err(|_| format!("{a} isn't an address Pakyard can use"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("The address must be http:// or https://".into());
    }
    let host = u.host_str().filter(|h| !h.is_empty()).ok_or("The address has no host")?;
    let port = u.port().unwrap_or(if u.scheme() == "https" { 443 } else { DEFAULT_PORT });
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    Ok(format!("{}://{host}:{port}", u.scheme()))
}

/// The Rattleboard app's program on this computer, if it's installed.
pub fn find_binary() -> Option<std::path::PathBuf> {
    let mut c: Vec<std::path::PathBuf> = vec![];
    let home = crate::platform::home_dir().map(std::path::PathBuf::from);
    if cfg!(target_os = "macos") {
        c.push("/Applications/Rattleboard.app/Contents/MacOS/rattleboard".into());
        if let Some(h) = &home {
            c.push(h.join("Applications/Rattleboard.app/Contents/MacOS/rattleboard"));
        }
    }
    if cfg!(windows) {
        for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(d) = std::env::var_os(var) {
                c.push(std::path::PathBuf::from(d).join("Rattleboard").join("rattleboard.exe"));
            }
        }
    }
    if cfg!(target_os = "linux") {
        c.push("/usr/bin/rattleboard".into());
    }
    c.into_iter().find(|p| p.is_file()).or_else(|| crate::platform::find_program("rattleboard"))
}

/// This computer's Rattleboard API (its port from Rattleboard's own settings).
pub fn local_url() -> String {
    let port = dirs::config_dir()
        .map(|d| d.join(RB_IDENTIFIER).join("settings.json"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["serverPort"].as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(DEFAULT_PORT);
    format!("http://127.0.0.1:{port}")
}

fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).trim_end_matches('/').to_string()
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_secs(6)).build().expect("http client")
}

fn describe(e: &reqwest::Error, url: &str) -> String {
    let host = host_of(url);
    if e.is_timeout() {
        format!("{host} didn't answer in time")
    } else if e.is_connect() {
        format!("Couldn't connect to {host}. Is the board on, with its API server turned on?")
    } else {
        format!("Couldn't reach {host}")
    }
}

/// Whether a Rattleboard answers at `url` (a 401 without a key is a yes).
pub async fn running(url: &str) -> bool {
    match client().get(format!("{url}/rattleboard/info")).timeout(Duration::from_secs(2)).send().await {
        Ok(r) => matches!(r.status().as_u16(), 200 | 401),
        Err(_) => false,
    }
}

/// The board's name, checking the key works.
pub async fn probe(url: &str, key: &str) -> Result<String, String> {
    let r = client().get(format!("{url}/rattleboard/info")).header(KEY_HEADER, key).send().await.map_err(|e| describe(&e, url))?;
    match r.status().as_u16() {
        200 => {
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            if v["app"] != "rattleboard" {
                return Err("That isn't a Rattleboard".into());
            }
            Ok(v["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Rattleboard").to_string())
        }
        401 | 403 => Err("The board refused the key. Copy the pair link from Rattleboard → Settings → API server again.".into()),
        404 => Err("That board's Rattleboard is too old for notifications: update it".into()),
        s => Err(format!("The board answered {s}")),
    }
}

// ── Sending ─────────────────────────────────────────────────────────────────────────

/// Board text: upper case, only what a board has tiles for.
fn board_text(title: &str, body: &str) -> String {
    let clean = |s: &str| -> String {
        let mut out = String::new();
        for c in s.chars() {
            let c = match c {
                '—' | '–' => '-',
                '’' | '‘' => '\'',
                '→' => '-',
                c => c,
            };
            for u in c.to_uppercase() {
                if u.is_ascii_uppercase() || u.is_ascii_digit() || "!@#$()-+&=;:'\"%,./? ".contains(u) {
                    out.push(u);
                } else if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
        }
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    format!("{CHIP} {}\n{}", clean(title), clean(body))
}

async fn via_api(url: &str, key: &str, title: &str, body: &str, priority: &str) -> Result<(), String> {
    let payload = serde_json::json!({ "text": board_text(title, body), "seconds": SECONDS, "source": SOURCE, "priority": priority });
    let r = client()
        .post(format!("{url}/rattleboard/notify"))
        .header(KEY_HEADER, key)
        .json(&payload)
        .send()
        .await
        .map_err(|e| describe(&e, url))?;
    match r.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => Err("The board refused the key: pair it again in Settings".into()),
        404 => Err("That Rattleboard is too old for notifications: update it".into()),
        s => Err(format!("The board answered {s}")),
    }
}

#[cfg(desktop)]
async fn via_cli(title: &str, body: &str) -> Result<(), String> {
    let bin = find_binary().ok_or("Rattleboard isn't installed on this computer any more")?;
    let text = board_text(title, body).trim_start_matches(CHIP).trim().to_string();
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(["--notify", &text, "--color", "orange", "--seconds", &SECONDS.to_string(), "--source", SOURCE]).stdin(std::process::Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let out = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|_| "rattleboard --notify didn't finish in 20 s".to_string())?
        .map_err(|e| format!("Couldn't run rattleboard: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let line = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    Err(if line.is_empty() { "rattleboard --notify failed".into() } else { line })
}

/// Shows a note on the board. This computer's board has to be running (otherwise the caller
/// falls back to the desktop).
pub async fn send(b: &Board, title: &str, body: &str, priority: &str) -> Result<(), String> {
    match b.mode.as_str() {
        "network" => {
            let key = b.key.as_deref().ok_or("The board's key is missing: pair it again in Settings")?;
            via_api(&b.url, key, title, body, priority).await
        }
        "local" => {
            let url = local_url();
            if !running(&url).await {
                return Err("Rattleboard isn't running".into());
            }
            match &b.key {
                Some(k) => via_api(&url, k, title, body, priority).await,
                #[cfg(desktop)]
                None => via_cli(title, body).await,
                #[cfg(not(desktop))]
                None => Err("This board needs its pair link".into()),
            }
        }
        _ => Err("No board is connected".into()),
    }
}

/// Sends a notification where the settings say: `to` is "desktop", "rattleboard" or "both".
/// A board that can't be reached hands the notification to the desktop.
pub async fn deliver(to: &str, b: &Board, title: &str, body: &str, desktop: impl FnOnce()) {
    let board = to != "desktop" && b.on();
    let mut show_desktop = to != "rattleboard" || !b.on();
    if board {
        match send(b, title, body, "normal").await {
            Ok(()) => set_status("Sent a notification".into()),
            Err(e) => {
                set_status(format!("Couldn't send a notification: {e}{}", if show_desktop { "" } else { " (shown on the desktop instead)" }));
                show_desktop = true;
            }
        }
    }
    if show_desktop {
        desktop();
    }
}

/// The settings' test: "PAKYARD CONNECTED" on the board.
pub async fn test(b: &Board) -> Result<(), String> {
    let r = send(b, "Pakyard connected", "Notifications will show here", "normal").await;
    match &r {
        Ok(()) => set_status("Sent a test".into()),
        Err(e) => set_status(format!("Couldn't send the test: {e}")),
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_links_and_addresses() {
        let (u, k, n) = parse_pair("rattleboard://pair?v=2&url=http%3A%2F%2F192.168.1.20%3A7070&key=abc&name=Kitchen").unwrap();
        assert_eq!((u.as_str(), k.as_str(), n.as_str()), ("http://192.168.1.20:7070", "abc", "Kitchen"));
        assert!(parse_pair("https://example.com").is_err());
        assert_eq!(normalize_url("tv.local").unwrap(), "http://tv.local:7070");
        assert_eq!(normalize_url("https://board.example.com/").unwrap(), "https://board.example.com:443");
    }

    #[test]
    fn text_fits_the_tiles() {
        assert_eq!(board_text("Updates ready", "Firefox 128 — OBS 31.1 (Homebrew)"), "{64} UPDATES READY\nFIREFOX 128 - OBS 31.1 (HOMEBREW)");
        assert_eq!(board_text("Pakyard", "café → ok"), "{64} PAKYARD\nCAF - OK");
    }
}
