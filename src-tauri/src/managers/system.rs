//! Operating-system updates: macOS Software Update, Windows Update, Microsoft Store apps and
//! Linux firmware (fwupd). They show up beside the package managers so the Updates page
//! covers the whole machine.

use super::windows::parse_winget;
use super::*;
use crate::exec::capture;
use anyhow::bail;
use serde_json::Value;

fn no_search() -> Result<Vec<Package>> {
    bail!("System updates can't be searched")
}

// ── macOS Software Update ───────────────────────────────────────────────────────────

pub struct MacUpdate;

static MACOS: Meta = Meta {
    id: "softwareupdate",
    name: "macOS updates",
    program: "softwareupdate",
    platforms: MAC,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://support.apple.com/en-us/108382",
    blurb: "System and security updates from Apple",
    refresh: false,
    system: true,
    search: false,
};

/// `softwareupdate -l`:
/// ```text
/// * Label: macOS Sequoia 15.2-24C101
///     Title: macOS Sequoia 15.2, Version: 15.2, Size: 3000000KiB, Recommended: YES, Action: restart,
/// ```
/// "3021934KiB" → "2.9 GB".
fn human_kib(v: &str) -> String {
    let Ok(kib) = v.trim_end_matches("KiB").trim().parse::<f64>() else { return v.to_string() };
    let mb = kib / 1024.0;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{:.0} MB", mb.max(1.0))
    }
}

pub fn parse_softwareupdate(text: &str) -> Vec<Package> {
    let mut out: Vec<Package> = vec![];
    for line in text.lines() {
        let l = line.trim();
        if let Some(label) = l.strip_prefix("* Label:") {
            out.push(Package::new(label.trim(), None));
        } else if l.starts_with("Title:") {
            if let Some(p) = out.last_mut() {
                let field = |k: &str| {
                    l.split(", ").find_map(|f| f.trim().strip_prefix(k).map(|v| v.trim().trim_end_matches(',').to_string()))
                };
                if let Some(t) = field("Title:") {
                    p.name = t;
                }
                p.latest = field("Version:");
                let restart = field("Action:").is_some_and(|a| a == "restart");
                let size = field("Size:").map(|v| human_kib(&v));
                p.description = Some(
                    [size, restart.then(|| "needs a restart".to_string())].into_iter().flatten().collect::<Vec<_>>().join(" · "),
                );
                p.kind = Some(if field("Recommended:").is_some_and(|r| r == "YES") { "recommended" } else { "optional" }.into());
            }
        }
    }
    out
}

#[async_trait]
impl Manager for MacUpdate {
    fn meta(&self) -> &'static Meta {
        &MACOS
    }
    async fn version(&self) -> Option<String> {
        let name = capture(&Cmd::new("sw_vers", &["-productName"])).await.ok()?.stdout;
        let ver = capture(&Cmd::new("sw_vers", &["-productVersion"])).await.ok()?.stdout;
        Some(format!("{} {}", name.trim(), ver.trim()))
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        // "Installed" is the system itself.
        let ver = capture(&Cmd::new("sw_vers", &["-productVersion"])).await?.stdout_or_err()?;
        let build = capture(&Cmd::new("sw_vers", &["-buildVersion"])).await.map(|o| o.stdout).unwrap_or_default();
        Ok(vec![Package {
            name: "macOS".into(),
            description: Some(format!("build {}", build.trim())),
            kind: Some("system".into()),
            ..Package::new("macOS", Some(ver.trim().into()))
        }])
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        // The list goes to stdout and "No new software available." to stderr.
        let out = capture(&Cmd::new("softwareupdate", &["--list", "--no-scan"])).await?;
        let mut pkgs = parse_softwareupdate(&out.stdout);
        if pkgs.is_empty() {
            let out = capture(&Cmd::new("softwareupdate", &["--list"])).await?;
            pkgs = parse_softwareupdate(&out.stdout);
        }
        Ok(pkgs)
    }
    async fn search(&self, _s: &Scope, _q: &str) -> Result<Vec<Package>> {
        no_search()
    }
    fn install(&self, _s: &Scope, _p: &Package) -> Result<Cmd> {
        bail!("Apple's updates are installed with Update")
    }
    fn uninstall(&self, _s: &Scope, _p: &Package) -> Result<Cmd> {
        bail!("System updates can't be removed")
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        // Installing needs an administrator; updates that need a restart restart the Mac
        // only when the user asked for it (-R isn't passed), so the update waits for one.
        Ok(match p {
            Some(p) => Cmd::new("softwareupdate", &["--install", &p.id, "--agree-to-license"]),
            None => Cmd::new("softwareupdate", &["--install", "--all", "--agree-to-license"]),
        }
        .elevated())
    }
}

// ── Windows Update ──────────────────────────────────────────────────────────────────

pub struct WinUpdate;

static WINUPDATE: Meta = Meta {
    id: "windowsupdate",
    name: "Windows Update",
    program: "powershell",
    platforms: WIN,
    project: false,
    global: true,
    markers: &[],
    homepage: "ms-settings:windowsupdate",
    blurb: "Windows, driver and Defender updates",
    refresh: false,
    system: true,
    search: false,
};

const WU_SEARCH: &str = r#"$ErrorActionPreference='Stop'
$s = New-Object -ComObject Microsoft.Update.Session
$r = $s.CreateUpdateSearcher().Search("IsInstalled=0 and IsHidden=0")
@($r.Updates | ForEach-Object { [pscustomobject]@{ Id = $_.Identity.UpdateID; Title = $_.Title; Kb = ($_.KBArticleIDs -join ','); Size = [int64]$_.MaxDownloadSize; Reboot = [bool]$_.InstallationBehavior.RebootBehavior; Category = (@($_.Categories | ForEach-Object Name) -join ', ') } }) | ConvertTo-Json -Compress"#;

fn wu_install_script(id: Option<&str>) -> String {
    let filter = match id {
        Some(id) => format!("| Where-Object {{ $_.Identity.UpdateID -eq '{}' }}", id.replace('\'', "")),
        None => String::new(),
    };
    format!(
        r#"$ErrorActionPreference='Stop'
$s = New-Object -ComObject Microsoft.Update.Session
$found = $s.CreateUpdateSearcher().Search("IsInstalled=0 and IsHidden=0").Updates
$list = New-Object -ComObject Microsoft.Update.UpdateColl
@($found {filter}) | ForEach-Object {{ if (-not $_.EulaAccepted) {{ $_.AcceptEula() }}; [void]$list.Add($_) }}
if ($list.Count -eq 0) {{ 'Nothing to install.'; exit 0 }}
'Downloading ' + $list.Count + ' update(s)...'
$d = $s.CreateUpdateDownloader(); $d.Updates = $list; [void]$d.Download()
'Installing...'
$i = $s.CreateUpdateInstaller(); $i.Updates = $list; $res = $i.Install()
'Result code: ' + $res.ResultCode
if ($res.RebootRequired) {{ 'Restart Windows to finish.' }}"#
    )
}

pub fn parse_wu(json: &str) -> Result<Vec<Package>> {
    if json.trim().is_empty() {
        return Ok(vec![]);
    }
    let v: Value = serde_json::from_str(json.trim())?;
    let items = if v.is_array() { v.as_array().cloned().unwrap_or_default() } else { vec![v] };
    Ok(items
        .into_iter()
        .filter_map(|u| {
            let title = u["Title"].as_str()?.to_string();
            let kb = u["Kb"].as_str().filter(|k| !k.is_empty()).map(|k| format!("KB{k}"));
            let size = u["Size"].as_i64().filter(|s| *s > 0).map(|s| format!("{} MB", s / 1_048_576));
            let reboot = u["Reboot"].as_bool().unwrap_or(false).then(|| "needs a restart".to_string());
            Some(Package {
                id: u["Id"].as_str().unwrap_or(&title).to_string(),
                name: title,
                version: None,
                latest: kb.clone().or(Some("new".into())),
                description: Some(
                    [u["Category"].as_str().map(String::from), size, reboot].into_iter().flatten().collect::<Vec<_>>().join(" · "),
                ),
                kind: None,
                held: false,
                security: None,
            })
        })
        .collect())
}

fn ps(script: &str) -> Cmd {
    Cmd::new("powershell", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
}

#[async_trait]
impl Manager for WinUpdate {
    fn meta(&self) -> &'static Meta {
        &WINUPDATE
    }
    async fn version(&self) -> Option<String> {
        let out = capture(&ps("(Get-CimInstance Win32_OperatingSystem | ForEach-Object { $_.Caption + ' ' + $_.Version })")).await.ok()?;
        Some(out.stdout.trim().to_string())
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&ps("Get-CimInstance Win32_OperatingSystem | ForEach-Object { $_.Caption + '|' + $_.Version + '|' + $_.BuildNumber }"))
            .await?
            .stdout_or_err()?;
        let f: Vec<&str> = out.trim().split('|').collect();
        Ok(vec![Package {
            name: f.first().unwrap_or(&"Windows").to_string(),
            description: f.get(2).map(|b| format!("build {b}")),
            kind: Some("system".into()),
            ..Package::new("Windows", f.get(1).map(|s| s.to_string()))
        }])
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        parse_wu(&capture(&ps(WU_SEARCH)).await?.stdout_or_err()?)
    }
    async fn search(&self, _s: &Scope, _q: &str) -> Result<Vec<Package>> {
        no_search()
    }
    fn install(&self, _s: &Scope, _p: &Package) -> Result<Cmd> {
        bail!("Windows updates are installed with Update")
    }
    fn uninstall(&self, _s: &Scope, _p: &Package) -> Result<Cmd> {
        bail!("Remove Windows updates in Settings → Windows Update → Update history")
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(ps(&wu_install_script(p.map(|p| p.id.as_str()))).elevated())
    }
}

// ── Microsoft Store ─────────────────────────────────────────────────────────────────

pub struct MsStore;

static MSSTORE: Meta = Meta {
    id: "msstore",
    name: "Microsoft Store",
    program: "winget",
    platforms: WIN,
    project: false,
    global: true,
    markers: &[],
    homepage: "ms-windows-store://downloadsandupdates",
    blurb: "Store apps, through winget",
    refresh: false,
    system: true,
    search: true,
};

const STORE: &[&str] = &["--source", "msstore", "--accept-source-agreements", "--disable-interactivity"];

#[async_trait]
impl Manager for MsStore {
    fn meta(&self) -> &'static Meta {
        &MSSTORE
    }
    async fn version(&self) -> Option<String> {
        Some("Microsoft Store".into())
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        Ok(parse_winget(&capture(&Cmd::new("winget", &["list"]).args_if(true, STORE)).await?.stdout))
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("winget", &["upgrade"]).args_if(true, STORE)).await?;
        Ok(parse_winget(&out.stdout).into_iter().filter(|p| p.latest.is_some()).collect())
    }
    async fn search(&self, _s: &Scope, q: &str) -> Result<Vec<Package>> {
        let out = capture(&Cmd::new("winget", &["search", q]).args_if(true, STORE)).await?;
        Ok(parse_winget(&out.stdout).into_iter().map(|p| Package { latest: p.version, version: None, ..p }).collect())
    }
    fn install(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("winget", &["install", "--id", &p.id, "--exact", "--accept-package-agreements"]).args_if(true, STORE))
    }
    fn uninstall(&self, _s: &Scope, p: &Package) -> Result<Cmd> {
        Ok(Cmd::new("winget", &["uninstall", "--id", &p.id, "--exact"]).args_if(true, STORE))
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => Cmd::new("winget", &["upgrade", "--id", &p.id, "--exact", "--accept-package-agreements"]),
            None => Cmd::new("winget", &["upgrade", "--all", "--accept-package-agreements"]),
        }
        .args_if(true, STORE))
    }
}

// ── Linux firmware (fwupd) ──────────────────────────────────────────────────────────

pub struct Fwupd;

static FWUPD: Meta = Meta {
    id: "fwupd",
    name: "Firmware",
    program: "fwupdmgr",
    platforms: LINUX,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://fwupd.org",
    blurb: "Device firmware from the Linux Vendor Firmware Service",
    refresh: true,
    system: true,
    search: false,
};

pub fn parse_fwupd(json: &str, updates: bool) -> Result<Vec<Package>> {
    if json.trim().is_empty() {
        return Ok(vec![]);
    }
    let v: Value = serde_json::from_str(json)?;
    Ok(v["Devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let name = d["Name"].as_str()?.to_string();
            let latest = d["Releases"].as_array().and_then(|r| r.first()).and_then(|r| r["Version"].as_str()).map(String::from);
            if updates && latest.is_none() {
                return None;
            }
            Some(Package {
                id: d["DeviceId"].as_str().unwrap_or(&name).to_string(),
                description: d["Vendor"].as_str().map(String::from),
                version: d["Version"].as_str().map(String::from),
                latest: if updates { latest } else { None },
                kind: None,
                name,
                held: false,
                security: None,
            })
        })
        .collect())
}

#[async_trait]
impl Manager for Fwupd {
    fn meta(&self) -> &'static Meta {
        &FWUPD
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        parse_fwupd(&capture(&Cmd::new("fwupdmgr", &["get-devices", "--json"])).await?.stdout_or_err()?, false)
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        // Exit code 2 means "no updates"; the JSON is what matters.
        let out = capture(&Cmd::new("fwupdmgr", &["get-updates", "--json"])).await?;
        parse_fwupd(&out.stdout, true)
    }
    async fn search(&self, _s: &Scope, _q: &str) -> Result<Vec<Package>> {
        no_search()
    }
    fn install(&self, _s: &Scope, _p: &Package) -> Result<Cmd> {
        bail!("Firmware is installed with Update")
    }
    fn uninstall(&self, _s: &Scope, _p: &Package) -> Result<Cmd> {
        bail!("Firmware can't be removed")
    }
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        Ok(match p {
            Some(p) => Cmd::new("fwupdmgr", &["update", &p.id, "--assume-yes", "--no-reboot-check"]),
            None => Cmd::new("fwupdmgr", &["update", "--assume-yes", "--no-reboot-check"]),
        })
    }
    fn refresh(&self) -> Option<Cmd> {
        Some(Cmd::new("fwupdmgr", &["refresh", "--force"]))
    }
}

// ── Ubuntu's next release ───────────────────────────────────────────────────────────

pub struct UbuntuRelease;

static UBUNTU: Meta = Meta {
    id: "ubuntu",
    name: "Ubuntu release",
    program: "do-release-upgrade",
    platforms: LINUX,
    project: false,
    global: true,
    markers: &[],
    homepage: "https://ubuntu.com/server/docs/how-to/software/upgrade-your-release/",
    blurb: "The next version of Ubuntu itself",
    refresh: false,
    system: true,
    search: false,
};

/// "New release '26.04 LTS' available." from `do-release-upgrade -c`.
pub fn parse_ubuntu_release(text: &str) -> Option<String> {
    let l = text.lines().find(|l| l.trim_start().starts_with("New release"))?;
    Some(l.split('\'').nth(1)?.trim().to_string()).filter(|v| !v.is_empty())
}

fn ubuntu_now() -> Package {
    let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let v = text.lines().find_map(|l| l.strip_prefix("VERSION_ID=")).map(|v| v.trim_matches('"').to_string());
    Package { name: "Ubuntu".into(), ..Package::new("ubuntu", v) }
}

/// The upgrader's own window, which explains what it will do and asks before each step.
const UBUNTU_WINDOW: &str = "/usr/lib/ubuntu-release-upgrader/check-new-release-gtk";

#[async_trait]
impl Manager for UbuntuRelease {
    fn meta(&self) -> &'static Meta {
        &UBUNTU
    }
    async fn version(&self) -> Option<String> {
        ubuntu_now().version.map(|v| format!("Ubuntu {v}"))
    }
    async fn list(&self, _s: &Scope) -> Result<Vec<Package>> {
        Ok(vec![ubuntu_now()])
    }
    async fn outdated(&self, _s: &Scope) -> Result<Vec<Package>> {
        // Exit code 1 means there isn't one.
        let out = capture(&Cmd::new("do-release-upgrade", &["-c"])).await?;
        Ok(parse_ubuntu_release(&out.stdout)
            .map(|v| Package { latest: Some(v), description: Some("A new release of the whole system. It asks before each step, and wants a restart.".into()), ..ubuntu_now() })
            .into_iter()
            .collect())
    }
    async fn search(&self, _s: &Scope, _q: &str) -> Result<Vec<Package>> {
        no_search()
    }
    fn install(&self, _s: &Scope, _p: &Package) -> Result<Cmd> {
        bail!("The next release is installed with Update")
    }
    fn uninstall(&self, _s: &Scope, _p: &Package) -> Result<Cmd> {
        bail!("Ubuntu can't be removed")
    }
    // Never part of "update everything": it's a new system, not an update.
    fn upgrade(&self, _s: &Scope, p: Option<&Package>) -> Result<Cmd> {
        if p.is_none() {
            bail!("A new Ubuntu release is upgraded to on its own")
        }
        if !std::path::Path::new(UBUNTU_WINDOW).exists() {
            bail!("Back up first, then run this in a terminal: sudo do-release-upgrade")
        }
        Ok(Cmd::new(UBUNTU_WINDOW, &[]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn softwareupdate_list() {
        let out = "Software Update Tool\n\nFinding available software\nSoftware Update found the following new or updated software:\n* Label: macOS Sequoia 15.2-24C101\n\tTitle: macOS Sequoia 15.2, Version: 15.2, Size: 3021934KiB, Recommended: YES, Action: restart, \n* Label: Safari18.2SequoiaAuto-18.2\n\tTitle: Safari, Version: 18.2, Size: 210112KiB, Recommended: YES, \n";
        let p = parse_softwareupdate(out);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].id, "macOS Sequoia 15.2-24C101");
        assert_eq!(p[0].name, "macOS Sequoia 15.2");
        assert_eq!(p[0].latest.as_deref(), Some("15.2"));
        assert!(p[0].description.as_deref().unwrap().contains("restart"));
        assert!(p[0].description.as_deref().unwrap().starts_with("2.9 GB"));
        assert_eq!(p[1].name, "Safari");
    }

    #[test]
    fn windows_update_json() {
        let one = r#"{"Id":"abc","Title":"2026-12 Cumulative Update","Kb":"5050001","Size":734003200,"Reboot":true,"Category":"Security Updates"}"#;
        let p = parse_wu(one).unwrap();
        assert_eq!(p[0].latest.as_deref(), Some("KB5050001"));
        assert!(p[0].description.as_deref().unwrap().contains("restart"));
        assert_eq!(parse_wu("[]").unwrap().len(), 0);
    }

    #[test]
    fn ubuntu_release() {
        assert_eq!(parse_ubuntu_release("Checking for a new Ubuntu release\nNew release '24.04.3 LTS' available.\nRun 'do-release-upgrade' to upgrade to it.\n").as_deref(), Some("24.04.3 LTS"));
        assert_eq!(parse_ubuntu_release("Checking for a new Ubuntu release\nThere is no development version of an LTS available."), None);
    }

    #[test]
    fn fwupd_updates() {
        let j = r#"{"Devices":[{"Name":"UEFI dbx","DeviceId":"d1","Version":"217","Vendor":"Linux Foundation","Releases":[{"Version":"371"}]},{"Name":"SSD","DeviceId":"d2","Version":"1.0","Releases":[]}]}"#;
        let p = parse_fwupd(j, true).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].latest.as_deref(), Some("371"));
    }
}
