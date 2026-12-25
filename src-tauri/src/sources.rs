//! Release sources: GitHub, GitLab (gitlab.com or self-hosted) and Forgejo/Gitea hosts
//! such as Codeberg, plus the Android stores F-Droid and IzzyOnDroid. Each turns a link into
//! a list of releases with assets.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Github,
    Gitlab,
    Forgejo,
    /// F-Droid or IzzyOnDroid (by host): the path is the app's package name.
    Fdroid,
}

/// The F-Droid repositories Pakyard reads.
pub const FDROID: &str = "f-droid.org";
pub const IZZY: &str = "apt.izzysoft.de";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    pub kind: SourceKind,
    pub host: String,
    /// "owner/name" (GitLab may have nested groups: "group/sub/name").
    pub path: String,
}

impl Repo {
    pub fn web_url(&self) -> String {
        if self.kind == SourceKind::Fdroid {
            return match self.host.as_str() {
                IZZY => format!("https://{IZZY}/fdroid/index/apk/{}", self.path),
                _ => format!("https://{FDROID}/packages/{}", self.path),
            };
        }
        format!("https://{}/{}", self.host, self.path)
    }
    pub fn name(&self) -> &str {
        if self.kind == SourceKind::Fdroid {
            // "com.looker.droidify": the last part is the nearest thing to a name.
            return self.path.rsplit('.').next().unwrap_or(&self.path);
        }
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub size: u64,
    /// The file's SHA-256 (hex), when the host publishes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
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

    if let Some(repo) = fdroid_link(&host, &segs) {
        return repo;
    }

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
        SourceKind::Fdroid => unreachable!("handled above"),
    };
    Ok(Repo { kind, host, path })
}

/// An app's page on F-Droid (in any language) or IzzyOnDroid.
fn fdroid_link(host: &str, segs: &[&str]) -> Option<Result<Repo>> {
    let package = match host.trim_start_matches("www.") {
        FDROID => segs.iter().position(|s| *s == "packages").and_then(|i| segs.get(i + 1)),
        IZZY => segs.iter().position(|s| *s == "apk" || *s == "packages").and_then(|i| segs.get(i + 1)),
        _ => return None,
    };
    Some(match package.filter(|p| is_package(p)) {
        Some(p) => Ok(Repo { kind: SourceKind::Fdroid, host: host.trim_start_matches("www.").into(), path: p.to_string() }),
        None => Err(anyhow!("Link to the app's own page there, like https://{FDROID}/packages/org.videolan.vlc")),
    })
}

/// "org.videolan.vlc": an Android package name.
pub fn is_package(s: &str) -> bool {
    s.contains('.') && !s.starts_with('.') && !s.ends_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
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
        SourceKind::Fdroid => fdroid(http, repo).await,
    }
}

/// F-Droid's answer about a package. IzzyOnDroid writes its numbers as text.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FdPackage {
    suggested_version_code: serde_json::Value,
    #[serde(default)]
    packages: Vec<FdBuild>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FdBuild {
    version_name: String,
    version_code: serde_json::Value,
}

fn code(v: &serde_json::Value) -> u64 {
    v.as_u64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0)
}

impl FdPackage {
    pub fn has_code(&self, c: u64) -> bool {
        self.packages.iter().any(|b| code(&b.version_code) == c)
    }
}

fn fdroid_base(host: &str) -> String {
    if host == IZZY { format!("https://{IZZY}/fdroid") } else { format!("https://{FDROID}") }
}

/// What a store knows about a package: None when it doesn't have it.
pub async fn fdroid_package(http: &reqwest::Client, host: &str, package: &str) -> Result<Option<FdPackage>> {
    let what = if host == IZZY { "IzzyOnDroid" } else { "F-Droid" };
    let r = http.get(format!("{}/api/v1/packages/{package}", fdroid_base(host))).send().await.with_context(|| format!("Couldn't reach {what}"))?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !r.status().is_success() {
        bail!("{what} answered {}", r.status());
    }
    let v: serde_json::Value = r.json().await.with_context(|| format!("{what} sent something unexpected"))?;
    // IzzyOnDroid says "not found" with a 200.
    if v.get("packages").is_none() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_value(v)?))
}

/// An app found by searching F-Droid.
#[derive(Debug, Clone, Serialize)]
pub struct FdFound {
    pub name: String,
    pub summary: String,
    pub icon: Option<String>,
    pub url: String,
    pub package: String,
}

/// Searches F-Droid by name and description, best matches first as F-Droid orders them.
pub async fn fdroid_search(http: &reqwest::Client, q: &str) -> Result<Vec<FdFound>> {
    let v: serde_json::Value = get_json(http.get("https://search.f-droid.org/api/search_apps").query(&[("q", q), ("lang", "en")]), "F-Droid's search").await?;
    Ok(fdroid_found(&v))
}

fn fdroid_found(v: &serde_json::Value) -> Vec<FdFound> {
    let text = |a: &serde_json::Value, k: &str| a[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    v["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let repo = parse(a["url"].as_str()?).ok().filter(|r| r.kind == SourceKind::Fdroid)?;
            Some(FdFound {
                name: text(a, "name").unwrap_or_else(|| repo.name().to_string()),
                summary: text(a, "summary").unwrap_or_default(),
                icon: text(a, "icon").filter(|i| i.starts_with("https://")),
                url: repo.web_url(),
                package: repo.path,
            })
        })
        .take(50)
        .collect()
}

/// The app's page on F-Droid or IzzyOnDroid.
pub async fn fdroid_page(http: &reqwest::Client, host: &str, package: &str) -> Result<String> {
    let url = if host == IZZY { format!("https://{IZZY}/fdroid/index/apk/{package}") } else { format!("https://{FDROID}/en/packages/{package}/") };
    Ok(http.get(url).send().await?.error_for_status()?.text().await?)
}

/// The app's source repository, from its page: where its developer may publish releases.
pub fn fdroid_source_link(page: &str) -> Option<String> {
    let re = regex::Regex::new(r#"href=["'](https://[^"']+)["'][^>]*>\s*Source(?: Code)?\s*</a>"#).ok()?;
    Some(re.captures(page)?.get(1)?.as_str().to_string())
}

/// Which processors each build is for, from the app's page: version code → "arm64-v8a", or
/// "universal" for a build with several. Builds that run anywhere aren't listed.
fn fdroid_abis(page: &str) -> std::collections::HashMap<u64, String> {
    let abi = regex::Regex::new(r#"package-nativecode">\s*([\w-]+)"#).expect("abi pattern");
    let apk = regex::Regex::new(r#"/repo/[\w.]+_(\d+)\.apk""#).expect("apk pattern");
    page.split(r#"class="package-version""#)
        .skip(1)
        .filter_map(|part| {
            let code = apk.captures(part)?.get(1)?.as_str().parse().ok()?;
            let abis: Vec<&str> = abi.captures_iter(part).filter_map(|c| Some(c.get(1)?.as_str())).collect();
            match abis.as_slice() {
                [] => None,
                [one] => Some((code, one.to_string())),
                _ => Some((code, "universal".into())),
            }
        })
        .collect()
}

/// Groups a package's builds into releases: F-Droid lists one build per processor for some
/// apps, all with the same version name.
fn fdroid_releases(repo: &Repo, p: &FdPackage, abis: &std::collections::HashMap<u64, String>) -> Vec<Release> {
    let suggested = code(&p.suggested_version_code);
    let mut out: Vec<Release> = vec![];
    for b in &p.packages {
        let c = code(&b.version_code);
        let file = format!("{}_{c}", repo.path);
        let asset = Asset {
            name: format!("{file}{}.apk", abis.get(&c).map(|a| format!("-{a}")).unwrap_or_default()),
            url: format!("{}/repo/{file}.apk", fdroid_base(&repo.host)),
            size: 0,
            sha256: None,
        };
        // Newer than the build the store suggests: a beta.
        let beta = suggested > 0 && c > suggested;
        match out.iter_mut().find(|r| r.tag == b.version_name) {
            Some(r) => {
                r.assets.push(asset);
                r.prerelease &= beta;
            }
            None => out.push(Release {
                version: crate::version::from_tag(&b.version_name),
                title: b.version_name.clone(),
                tag: b.version_name.clone(),
                notes: String::new(),
                published_at: None,
                prerelease: beta,
                html_url: repo.web_url(),
                assets: vec![asset],
            }),
        }
    }
    out
}

async fn fdroid(http: &reqwest::Client, repo: &Repo) -> Result<Vec<Release>> {
    let what = if repo.host == IZZY { "IzzyOnDroid" } else { "F-Droid" };
    let Some(p) = fdroid_package(http, &repo.host, &repo.path).await? else { bail!("{} isn't on {what}", repo.path) };
    // Only apps with several builds of a version need the page that says which is which.
    let plain = fdroid_releases(repo, &p, &Default::default());
    if repo.host == IZZY || plain.iter().all(|r| r.assets.len() < 2) {
        return Ok(plain);
    }
    let page = fdroid_page(http, &repo.host, &repo.path).await.with_context(|| format!("Couldn't read the app's page on {what}"))?;
    Ok(fdroid_releases(repo, &p, &fdroid_abis(&page)))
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
    /// "sha256:…" (GitHub only).
    #[serde(default)]
    digest: Option<String>,
}

impl From<GhAsset> for Asset {
    fn from(a: GhAsset) -> Asset {
        let sha256 = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase);
        Asset { name: a.name, url: a.browser_download_url, size: a.size, sha256 }
    }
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
                .map(Asset::from)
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
                .map(|l| Asset { name: l.name, url: l.direct_asset_url.unwrap_or(l.url), size: 0, sha256: None })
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
                .map(Asset::from)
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
        SourceKind::Fdroid => bail!("F-Droid doesn't use tokens"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fdroid_links() {
        let r = parse("https://f-droid.org/en/packages/org.videolan.vlc/").unwrap();
        assert_eq!((r.kind, r.path.as_str(), r.name()), (SourceKind::Fdroid, "org.videolan.vlc", "vlc"));
        assert_eq!(parse(&r.web_url()).unwrap(), r, "its own link reads back the same");
        let i = parse("https://apt.izzysoft.de/fdroid/index/apk/com.aurora.store").unwrap();
        assert_eq!((i.host.as_str(), i.path.as_str()), (IZZY, "com.aurora.store"));
        assert_eq!(parse(&i.web_url()).unwrap(), i);
        assert!(parse("https://f-droid.org/en/categories/").is_err());
    }

    #[test]
    fn fdroid_builds_per_processor() {
        let p: FdPackage = serde_json::from_str(
            r#"{"packageName":"a.b","suggestedVersionCode":12,"packages":[{"versionName":"2.0-beta","versionCode":20},{"versionName":"1.1","versionCode":12},{"versionName":"1.1","versionCode":11},{"versionName":"1.0","versionCode":"2"}]}"#,
        )
        .unwrap();
        let page = r#"<li class="package-version" id="latest"><code class="package-nativecode">x86_64</code><a href="https://f-droid.org/repo/a.b_12.apk">
            <li class="package-version" ><code class="package-nativecode">arm64-v8a</code><a href="https://f-droid.org/repo/a.b_11.apk">
            <li class="package-version" ><a href="https://f-droid.org/repo/a.b_2.apk"> <a href="https://github.com/x/y">Source Code</a>"#;
        let repo = Repo { kind: SourceKind::Fdroid, host: FDROID.into(), path: "a.b".into() };
        let r = fdroid_releases(&repo, &p, &fdroid_abis(page));
        assert_eq!(r.iter().map(|x| (x.version.as_str(), x.prerelease, x.assets.len())).collect::<Vec<_>>(), [("2.0-beta", true, 1), ("1.1", false, 2), ("1.0", false, 1)]);
        assert_eq!(r[1].assets[1].name, "a.b_11-arm64-v8a.apk");
        assert_eq!(r[1].assets[1].url, "https://f-droid.org/repo/a.b_11.apk");
        let phone = crate::platform::Platform { os: crate::platform::Os::Android, arch: crate::platform::Arch::Aarch64 };
        assert_eq!(crate::assets::rank(phone, &r[1].assets, None)[0].0.name, "a.b_11-arm64-v8a.apk");
        assert_eq!(fdroid_source_link(page).as_deref(), Some("https://github.com/x/y"));
    }

    #[test]
    fn fdroid_search_results() {
        let v = serde_json::json!({"apps": [
            {"name": "Markor", "summary": "Text editor", "icon": "https://ftp.fau.de/i.png", "url": "https://f-droid.org/en/packages/net.gsantner.markor"},
            {"name": "", "icon": "http://plain/i.png", "url": "https://f-droid.org/en/packages/a.b.thing"},
            {"name": "Elsewhere", "url": "https://evil.example/packages/x.y"}]});
        let r = fdroid_found(&v);
        assert_eq!(r.len(), 2, "only links to F-Droid itself");
        assert_eq!((r[0].package.as_str(), r[0].url.as_str()), ("net.gsantner.markor", "https://f-droid.org/packages/net.gsantner.markor"));
        assert_eq!((r[1].name.as_str(), r[1].icon.as_ref()), ("thing", None));
    }

    /// `cargo test -- --ignored fdroid_live`: the real services.
    #[tokio::test]
    #[ignore]
    async fn fdroid_live() {
        let http = client();
        let found = fdroid_search(&http, "markor").await.unwrap();
        assert!(found.iter().any(|f| f.package == "net.gsantner.markor"), "{found:?}");
        for link in ["https://f-droid.org/packages/org.videolan.vlc", "https://f-droid.org/packages/com.looker.droidify", "https://apt.izzysoft.de/fdroid/index/apk/com.aurora.store"] {
            let repo = parse(link).unwrap();
            let r = releases(&http, &repo, &Tokens::default()).await.unwrap();
            println!("{link}: {} {:?}", r[0].version, r[0].assets.iter().map(|a| &a.name).collect::<Vec<_>>());
            let page = fdroid_page(&http, &repo.host, &repo.path).await.unwrap();
            println!("  source {:?}", fdroid_source_link(&page));
            assert!(http.head(&r[0].assets[0].url).send().await.unwrap().status().is_success());
        }
    }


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
