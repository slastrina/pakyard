//! Release sources: GitHub, GitLab (gitlab.com or self-hosted) and Forgejo/Gitea hosts
//! such as Codeberg. Each turns a repository URL into a list of releases with assets.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Github,
    Gitlab,
    Forgejo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    pub kind: SourceKind,
    pub host: String,
    /// "owner/name" (GitLab may have nested groups: "group/sub/name").
    pub path: String,
}

impl Repo {
    pub fn web_url(&self) -> String {
        format!("https://{}/{}", self.host, self.path)
    }
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub title: String,
    pub notes: String,
    pub published_at: Option<String>,
    pub prerelease: bool,
    pub html_url: String,
    pub assets: Vec<Asset>,
}

/// Parse anything a user might paste: a repo URL, a release URL, "owner/repo", a git remote.
pub fn parse(input: &str) -> Result<Repo> {
    let s = input.trim().trim_end_matches('/').trim_end_matches(".git");
    if s.is_empty() {
        bail!("Paste a repository link, like https://github.com/owner/app");
    }
    // Bare "owner/repo" means GitHub.
    if !s.contains("://") && !s.starts_with("git@") && s.matches('/').count() == 1 && !s.contains('.') {
        return Ok(Repo { kind: SourceKind::Github, host: "github.com".into(), path: s.into() });
    }
    let s = if let Some(rest) = s.strip_prefix("git@") {
        format!("https://{}", rest.replacen(':', "/", 1))
    } else if !s.contains("://") {
        format!("https://{s}")
    } else {
        s.to_string()
    };
    let url = Url::parse(&s).context("That doesn't look like a link")?;
    let host = url.host_str().ok_or_else(|| anyhow!("The link has no host"))?.to_ascii_lowercase();
    let segs: Vec<&str> = url.path_segments().map(|s| s.filter(|p| !p.is_empty()).collect()).unwrap_or_default();

    let kind = if host == "github.com" || host == "www.github.com" {
        SourceKind::Github
    } else if host.contains("gitlab") {
        SourceKind::Gitlab
    } else {
        SourceKind::Forgejo
    };
    let host = host.trim_start_matches("www.").to_string();

    let path = match kind {
        SourceKind::Github | SourceKind::Forgejo => {
            if segs.len() < 2 {
                bail!("The link needs an owner and a repository, like https://{host}/owner/app");
            }
            format!("{}/{}", segs[0], segs[1])
        }
        SourceKind::Gitlab => {
            // Everything before "/-/" is the project path.
            let end = segs.iter().position(|s| *s == "-").unwrap_or(segs.len());
            if end < 2 {
                bail!("The link needs a group and a project, like https://{host}/group/app");
            }
            segs[..end].join("/")
        }
    };
    Ok(Repo { kind, host, path })
}

#[derive(Default, Clone)]
pub struct Tokens {
    pub github: Option<String>,
    /// gitlab.com only: a token is never sent to a different server.
    pub gitlab: Option<String>,
    /// Self-hosted GitLab and Forgejo/Gitea hosts, by host name.
    pub hosts: std::collections::BTreeMap<String, String>,
}

impl Tokens {
    /// The token for this repository's host, if there is one.
    pub fn for_repo(&self, repo: &Repo) -> Option<&str> {
        let t = match (repo.kind, repo.host.as_str()) {
            (SourceKind::Github, _) => self.github.as_deref(),
            (SourceKind::Gitlab, "gitlab.com") => self.gitlab.as_deref().or(self.hosts.get("gitlab.com").map(|s| s.as_str())),
            (_, host) => self.hosts.get(host).map(|s| s.as_str()),
        };
        t.filter(|t| !t.is_empty())
    }

    /// Is a token in use for this host?
    pub fn has(&self, host: &str) -> bool {
        let own = match host {
            "github.com" => self.github.as_deref(),
            "gitlab.com" => self.gitlab.as_deref(),
            _ => None,
        };
        own.or(self.hosts.get(host).map(|s| s.as_str())).is_some_and(|t| !t.is_empty())
    }
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("Pakyard/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .expect("HTTP client")
}

pub async fn releases(http: &reqwest::Client, repo: &Repo, tokens: &Tokens) -> Result<Vec<Release>> {
    match repo.kind {
        SourceKind::Github => github(http, repo, tokens.for_repo(repo)).await,
        SourceKind::Gitlab => gitlab(http, repo, tokens.for_repo(repo)).await,
        SourceKind::Forgejo => forgejo(http, repo, tokens.for_repo(repo)).await,
    }
}

async fn get_json<T: for<'de> Deserialize<'de>>(req: reqwest::RequestBuilder, what: &str) -> Result<T> {
    let resp = req.send().await.with_context(|| format!("Couldn't reach {what}"))?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        bail!("{what} wasn't found (or it's private: add a token in Settings)");
    }
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        bail!("{what} is rate-limiting requests. Add an access token in Settings to raise the limit");
    }
    if !status.is_success() {
        bail!("{what} answered {status}");
    }
    resp.json().await.with_context(|| format!("{what} sent something unexpected"))
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
    prerelease: bool,
    draft: bool,
    html_url: String,
    assets: Vec<GhAsset>,
}
#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

async fn github(http: &reqwest::Client, repo: &Repo, token: Option<&str>) -> Result<Vec<Release>> {
    let mut req = http
        .get(format!("https://api.github.com/repos/{}/releases?per_page=30", repo.path))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(t) = token.filter(|t| !t.is_empty()) {
        req = req.bearer_auth(t);
    }
    let list: Vec<GhRelease> = get_json(req, "GitHub").await?;
    Ok(list
        .into_iter()
        .filter(|r| !r.draft)
        .map(|r| Release {
            version: crate::version::from_tag(&r.tag_name),
            title: r.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| r.tag_name.clone()),
            tag: r.tag_name,
            notes: r.body.unwrap_or_default(),
            published_at: r.published_at,
            prerelease: r.prerelease,
            html_url: r.html_url,
            assets: r
                .assets
                .into_iter()
                .map(|a| Asset { name: a.name, url: a.browser_download_url, size: a.size })
                .collect(),
        })
        .collect())
}

#[derive(Deserialize)]
struct GlRelease {
    tag_name: String,
    name: Option<String>,
    description: Option<String>,
    released_at: Option<String>,
    #[serde(default)]
    upcoming_release: bool,
    #[serde(rename = "_links")]
    links: Option<GlLinks>,
    assets: GlAssets,
}
#[derive(Deserialize)]
struct GlLinks {
    #[serde(rename = "self")]
    this: Option<String>,
}
#[derive(Deserialize)]
struct GlAssets {
    #[serde(default)]
    links: Vec<GlLink>,
}
#[derive(Deserialize)]
struct GlLink {
    name: String,
    url: String,
    direct_asset_url: Option<String>,
}

async fn gitlab(http: &reqwest::Client, repo: &Repo, token: Option<&str>) -> Result<Vec<Release>> {
    let id: String = url::form_urlencoded::byte_serialize(repo.path.as_bytes()).collect();
    let mut req = http.get(format!("https://{}/api/v4/projects/{id}/releases?per_page=30", repo.host));
    if let Some(t) = token.filter(|t| !t.is_empty()) {
        req = req.header("PRIVATE-TOKEN", t);
    }
    let list: Vec<GlRelease> = get_json(req, "GitLab").await?;
    let web = repo.web_url();
    Ok(list
        .into_iter()
        .map(|r| Release {
            version: crate::version::from_tag(&r.tag_name),
            title: r.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| r.tag_name.clone()),
            html_url: r
                .links
                .and_then(|l| l.this)
                .unwrap_or_else(|| format!("{web}/-/releases/{}", r.tag_name)),
            tag: r.tag_name,
            notes: r.description.unwrap_or_default(),
            published_at: r.released_at,
            prerelease: r.upcoming_release,
            assets: r
                .assets
                .links
                .into_iter()
                .map(|l| Asset { name: l.name, url: l.direct_asset_url.unwrap_or(l.url), size: 0 })
                .collect(),
        })
        .collect())
}

async fn forgejo(http: &reqwest::Client, repo: &Repo, token: Option<&str>) -> Result<Vec<Release>> {
    // Forgejo and Gitea answer GitHub-shaped JSON on /api/v1.
    let mut req = http.get(format!("https://{}/api/v1/repos/{}/releases?limit=30", repo.host, repo.path));
    if let Some(t) = token {
        req = req.header("Authorization", format!("token {t}"));
    }
    let list: Vec<GhRelease> = get_json(req, &repo.host).await?;
    Ok(list
        .into_iter()
        .filter(|r| !r.draft)
        .map(|r| Release {
            version: crate::version::from_tag(&r.tag_name),
            title: r.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| r.tag_name.clone()),
            tag: r.tag_name,
            notes: r.body.unwrap_or_default(),
            published_at: r.published_at,
            prerelease: r.prerelease,
            html_url: r.html_url,
            assets: r
                .assets
                .into_iter()
                .map(|a| Asset { name: a.name, url: a.browser_download_url, size: a.size })
                .collect(),
        })
        .collect())
}

/// What a token can do right now, for Settings → Test.
pub async fn test_token(http: &reqwest::Client, kind: SourceKind, host: &str, token: &str) -> Result<String> {
    match kind {
        SourceKind::Github => {
            let v: serde_json::Value = get_json(
                http.get("https://api.github.com/rate_limit").bearer_auth(token).header("Accept", "application/vnd.github+json"),
                "GitHub",
            )
            .await?;
            let core = &v["resources"]["core"];
            let reset = core["reset"].as_u64().unwrap_or(0).saturating_sub(crate::store::now()) / 60;
            if core["limit"].as_u64().unwrap_or(0) <= 60 {
                bail!("GitHub didn't accept the token (still the anonymous limit of 60)");
            }
            Ok(format!(
                "Works: {} of {} checks left this hour, resets in {} min",
                core["remaining"], core["limit"], reset
            ))
        }
        SourceKind::Gitlab => {
            let v: serde_json::Value =
                get_json(http.get(format!("https://{host}/api/v4/user")).header("PRIVATE-TOKEN", token), host).await?;
            Ok(format!("Works: signed in to {host} as {}", v["username"].as_str().unwrap_or("?")))
        }
        SourceKind::Forgejo => {
            let v: serde_json::Value = get_json(
                http.get(format!("https://{host}/api/v1/user")).header("Authorization", format!("token {token}")),
                host,
            )
            .await?;
            Ok(format!("Works: signed in to {host} as {}", v["login"].as_str().unwrap_or("?")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_stay_on_their_host() {
        let mut t = Tokens { github: Some("gh".into()), gitlab: Some("gl".into()), ..Default::default() };
        t.hosts.insert("codeberg.org".into(), "cb".into());
        let r = |u: &str| parse(u).unwrap();
        assert_eq!(t.for_repo(&r("github.com/a/b")), Some("gh"));
        assert_eq!(t.for_repo(&r("gitlab.com/a/b")), Some("gl"));
        assert_eq!(t.for_repo(&r("https://gitlab.example.org/a/b")), None);
        assert_eq!(t.for_repo(&r("codeberg.org/a/b")), Some("cb"));
        assert_eq!(t.for_repo(&r("git.example.net/a/b")), None);
    }

    #[test]
    fn parses_links() {
        let r = parse("https://github.com/owner/app/releases/tag/v1.0").unwrap();
        assert_eq!((r.kind, r.path.as_str()), (SourceKind::Github, "owner/app"));
        let r = parse("owner/app").unwrap();
        assert_eq!(r.host, "github.com");
        let r = parse("git@github.com:owner/app.git").unwrap();
        assert_eq!(r.path, "owner/app");
        let r = parse("https://gitlab.com/group/sub/app/-/releases").unwrap();
        assert_eq!((r.kind, r.path.as_str()), (SourceKind::Gitlab, "group/sub/app"));
        let r = parse("codeberg.org/owner/app").unwrap();
        assert_eq!((r.kind, r.host.as_str()), (SourceKind::Forgejo, "codeberg.org"));
        assert!(parse("https://github.com/owner").is_err());
    }
}
