//! A package's details for the window: where it lives (homepage, source repository,
//! changelog) and, when its source is on GitHub, GitLab or Codeberg, the release notes between
//! the installed version and the newest. Each manager says where to look: Homebrew's JSON,
//! the npm registry, PyPI, crates.io, RubyGems, winget's `show` (which carries release notes
//! itself), and the system package tools' info.

use super::*;
use crate::exec::capture;
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Links {
    pub homepage: Option<String>,
    /// A repository link (any host).
    pub repository: Option<String>,
    pub changelog: Option<String>,
    pub description: Option<String>,
    /// Notes the manager itself has (winget), when there's no repository to ask.
    pub notes: Option<String>,
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("Pakyard/", env!("CARGO_PKG_VERSION"), " (+https://github.com/slastrina/pakyard)"))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .expect("http client")
}

async fn json(url: &str) -> Option<Value> {
    let r = http().get(url).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json().await.ok()
}

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|x| !x.is_empty()).map(String::from)
}

/// "git+https://github.com/a/b.git", "github:a/b", "git@github.com:a/b" → "https://github.com/a/b".
pub fn tidy_repo(url: &str) -> Option<String> {
    let mut u = url.trim().trim_start_matches("git+").trim_end_matches(".git").trim_end_matches('/').to_string();
    if let Some(rest) = u.strip_prefix("github:") {
        u = format!("https://github.com/{rest}");
    }
    if let Some(rest) = u.strip_prefix("git@") {
        u = format!("https://{}", rest.replacen(':', "/", 1));
    }
    u = u.replace("git://", "https://").replace("ssh://git@", "https://");
    u.starts_with("https://").then_some(u)
}

/// The owner/repo page from any URL on a code host: a release download, an archive, a page.
pub fn repo_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let host = u.host_str()?.trim_start_matches("www.");
    let segs: Vec<&str> = u.path_segments()?.filter(|x| !x.is_empty()).collect();
    match host {
        "github.com" | "gitlab.com" | "codeberg.org" if segs.len() >= 2 => Some(format!("https://{host}/{}/{}", segs[0], segs[1].trim_end_matches(".git"))),
        "raw.githubusercontent.com" | "objects.githubusercontent.com" if segs.len() >= 2 => Some(format!("https://github.com/{}/{}", segs[0], segs[1])),
        _ => None,
    }
}

fn line_value(text: &str, keys: &[&str]) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        keys.iter().any(|x| k.trim().eq_ignore_ascii_case(x)).then(|| v.trim().to_string()).filter(|v| !v.is_empty())
    })
}

/// winget's "Release Notes:" block: the indented lines after it.
fn winget_notes(text: &str) -> Option<String> {
    let mut out = vec![];
    let mut on = false;
    for l in text.lines() {
        if l.trim_start().starts_with("Release Notes:") {
            on = true;
            let first = l.split_once(':').map(|x| x.1.trim()).unwrap_or("");
            if !first.is_empty() {
                out.push(first.to_string());
            }
            continue;
        }
        if on {
            if !l.starts_with(' ') && !l.trim().is_empty() {
                break;
            }
            out.push(l.trim().to_string());
        }
    }
    let t = out.join("\n").trim().to_string();
    (!t.is_empty()).then_some(t)
}

/// Where a package's details are, from the manager that has it.
pub async fn links(manager: &str, p: &Package) -> Links {
    let id = p.id.as_str();
    let mut l = Links::default();
    match manager {
        "brew" => {
            let cask = p.kind.as_deref() == Some("cask");
            let cmd = Cmd::new("brew", &["info", "--json=v2"]).args_if(cask, &["--cask"]).arg(id);
            if let Some(v) = capture(&cmd).await.ok().and_then(|o| serde_json::from_str::<Value>(&o.stdout).ok()) {
                let f = if cask { &v["casks"][0] } else { &v["formulae"][0] };
                l.homepage = s(&f["homepage"]);
                l.description = s(&f["desc"]);
                let url = s(&f["url"]).or_else(|| s(&f["urls"]["stable"]["url"])).or_else(|| s(&f["urls"]["head"]["url"]));
                l.repository = url.as_deref().and_then(repo_of).or_else(|| l.homepage.as_deref().and_then(repo_of));
            }
            // Homebrew's own history of the formula or cask (core taps only).
            if !id.contains('/') {
                let first = id.chars().next().unwrap_or('a').to_ascii_lowercase();
                l.changelog.get_or_insert_with(|| {
                    if cask {
                        format!("https://github.com/Homebrew/homebrew-cask/commits/HEAD/Casks/{first}/{id}.rb")
                    } else {
                        format!("https://github.com/Homebrew/homebrew-core/commits/HEAD/Formula/{first}/{id}.rb")
                    }
                });
            }
        }
        "npm" | "pnpm" | "yarn" => {
            // A scoped name keeps its @ but escapes the slash: @types%2Fnode.
            let name = if id.starts_with('@') { id.replacen('/', "%2F", 1) } else { id.to_string() };
            if let Some(v) = json(&format!("https://registry.npmjs.org/{name}/latest")).await {
                l.homepage = s(&v["homepage"]);
                l.description = s(&v["description"]);
                let r = s(&v["repository"]["url"]).or_else(|| s(&v["repository"]));
                l.repository = r.as_deref().and_then(tidy_repo);
            }
        }
        "pip" | "pipx" | "uv" | "poetry" => {
            if let Some(v) = json(&format!("https://pypi.org/pypi/{id}/json")).await {
                let info = &v["info"];
                l.description = s(&info["summary"]);
                let urls: Vec<(String, String)> = info["project_urls"].as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.to_lowercase(), s(v)?))).collect()).unwrap_or_default();
                let pick = |words: &[&str]| urls.iter().find(|(k, _)| words.iter().any(|w| k.contains(w))).map(|(_, v)| v.clone());
                l.changelog = pick(&["changelog", "changes", "release notes", "history", "releases"]);
                l.homepage = pick(&["homepage", "home"]).or_else(|| s(&info["home_page"]));
                l.repository = pick(&["source", "repository", "code", "github"]).as_deref().and_then(tidy_repo).or_else(|| urls.iter().find_map(|(_, u)| repo_of(u)));
            }
        }
        "cargo" => {
            if let Some(v) = json(&format!("https://crates.io/api/v1/crates/{id}")).await {
                let c = &v["crate"];
                l.description = s(&c["description"]);
                l.homepage = s(&c["homepage"]);
                l.repository = s(&c["repository"]).as_deref().and_then(tidy_repo);
            }
        }
        "gem" => {
            if let Some(v) = json(&format!("https://rubygems.org/api/v1/gems/{id}.json")).await {
                l.description = s(&v["info"]);
                l.homepage = s(&v["homepage_uri"]);
                l.changelog = s(&v["changelog_uri"]);
                l.repository = s(&v["source_code_uri"]).as_deref().and_then(tidy_repo);
            }
        }
        "winget" | "msstore" => {
            let src: &[&str] = if manager == "msstore" { &["--source", "msstore"] } else { &[] };
            let cmd = Cmd::new("winget", &["show", "--id", id, "--exact", "--accept-source-agreements", "--disable-interactivity"]).args_if(true, src);
            if let Ok(o) = capture(&cmd).await {
                l.homepage = line_value(&o.stdout, &["Homepage", "Publisher Url"]);
                l.changelog = line_value(&o.stdout, &["Release Notes Url"]);
                l.description = line_value(&o.stdout, &["Description", "Short Description"]);
                l.notes = winget_notes(&o.stdout);
                l.repository = l.homepage.as_deref().and_then(repo_of);
            }
        }
        "choco" => {
            if let Ok(o) = capture(&Cmd::new("choco", &["info", id])).await {
                l.homepage = line_value(&o.stdout, &["Software Site"]);
                l.repository = line_value(&o.stdout, &["Software Source"]).as_deref().and_then(repo_of).or_else(|| l.homepage.as_deref().and_then(repo_of));
                l.changelog = line_value(&o.stdout, &["Release Notes"]).filter(|x| x.starts_with("http"));
            }
        }
        "scoop" => {
            if let Ok(o) = capture(&Cmd::new("scoop", &["info", id])).await {
                l.homepage = line_value(&o.stdout, &["Website"]);
                l.description = line_value(&o.stdout, &["Description"]);
                l.repository = l.homepage.as_deref().and_then(repo_of);
            }
        }
        "apt" => {
            if let Ok(o) = capture(&Cmd::new("apt-cache", &["show", id])).await {
                l.homepage = line_value(&o.stdout, &["Homepage"]);
                l.repository = l.homepage.as_deref().and_then(repo_of);
            }
        }
        "dnf" => {
            if let Ok(o) = capture(&Cmd::new("dnf", &["info", "-q", id])).await {
                l.homepage = line_value(&o.stdout, &["URL"]);
                l.description = line_value(&o.stdout, &["Summary"]);
                l.repository = l.homepage.as_deref().and_then(repo_of);
            }
        }
        "zypper" => {
            if let Ok(o) = capture(&Cmd::new("rpm", &["-qi", id])).await {
                l.homepage = line_value(&o.stdout, &["URL"]);
                l.description = line_value(&o.stdout, &["Summary"]);
                l.repository = l.homepage.as_deref().and_then(repo_of);
            }
        }
        "pacman" => {
            if let Ok(o) = capture(&Cmd::new("pacman", &["-Qi", id])).await {
                l.homepage = line_value(&o.stdout, &["URL"]);
                l.repository = l.homepage.as_deref().and_then(repo_of);
            }
        }
        "flatpak" => {
            l.homepage = Some(format!("https://flathub.org/apps/{id}"));
        }
        "snap" => {
            l.homepage = Some(format!("https://snapcraft.io/{id}"));
        }
        "mas" => {
            l.homepage = Some(format!("https://apps.apple.com/app/id{id}"));
        }
        _ => {}
    }
    if l.repository.is_none() {
        l.repository = l.changelog.as_deref().and_then(repo_of);
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_repositories() {
        assert_eq!(repo_of("https://github.com/BurntSushi/ripgrep/archive/refs/tags/14.1.1.tar.gz").as_deref(), Some("https://github.com/BurntSushi/ripgrep"));
        assert_eq!(repo_of("https://github.com/localsend/localsend/releases/download/v1.15.4/LocalSend-1.15.4.dmg").as_deref(), Some("https://github.com/localsend/localsend"));
        assert_eq!(repo_of("https://example.com/download"), None);
        assert_eq!(tidy_repo("git+https://github.com/microsoft/TypeScript.git").as_deref(), Some("https://github.com/microsoft/TypeScript"));
        assert_eq!(tidy_repo("git@github.com:sindresorhus/got.git").as_deref(), Some("https://github.com/sindresorhus/got"));
        assert_eq!(tidy_repo("github:yarnpkg/berry").as_deref(), Some("https://github.com/yarnpkg/berry"));
    }

    #[test]
    fn reads_winget_show() {
        let t = "Found Visual Studio Code [Microsoft.VisualStudioCode]\nVersion: 1.96.0\nHomepage: https://code.visualstudio.com\nRelease Notes:\n  - New editor\n  - Faster search\nRelease Notes Url: https://code.visualstudio.com/updates\nInstaller:\n  Type: inno\n";
        assert_eq!(winget_notes(t).as_deref(), Some("- New editor\n- Faster search"));
        assert_eq!(line_value(t, &["Release Notes Url"]).as_deref(), Some("https://code.visualstudio.com/updates"));
    }
}
