//! Which updates fix a known vulnerability, from OSV (osv.dev), the open database behind the
//! language ecosystems' own advisories. Off until it's turned on in Settings: it sends the
//! names and versions of out-of-date packages to osv.dev, and nothing else.

use crate::managers::Package;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

const API: &str = "https://api.osv.dev/v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Vuln {
    pub id: String,
    pub summary: String,
    /// "critical", "high", "moderate", "low", or "" when nobody rated it.
    pub severity: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Security {
    /// Known vulnerabilities in the installed version that the newest doesn't have.
    pub fixes: Vec<Vuln>,
    /// The worst severity among them.
    pub severity: String,
    /// The newest version is reported as malicious: don't install it.
    pub malicious: bool,
}

/// What OSV calls a manager's packages, or None when it doesn't cover them.
pub fn ecosystem(manager: &str) -> Option<&'static str> {
    Some(match manager {
        "npm" | "pnpm" | "yarn" => "npm",
        "pip" | "pipx" | "poetry" | "uv" => "PyPI",
        "cargo" => "crates.io",
        "gem" => "RubyGems",
        _ => return None,
    })
}

#[derive(Deserialize)]
struct Batch {
    results: Vec<Found>,
}
#[derive(Deserialize, Default)]
struct Found {
    #[serde(default)]
    vulns: Vec<FoundId>,
}
#[derive(Deserialize)]
struct FoundId {
    id: String,
}
#[derive(Deserialize)]
struct Detail {
    id: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    database_specific: serde_json::Value,
}

/// Details don't change much: asked for once per run.
static KNOWN: Mutex<Option<HashMap<String, (Vuln, Vec<String>)>>> = Mutex::new(None);

/// Marks the out-of-date packages whose update fixes something. Quietly does nothing when
/// OSV can't be reached: an update list without marks is still an update list.
pub async fn annotate(http: &reqwest::Client, manager: &str, list: &mut [Package]) {
    let Some(eco) = ecosystem(manager) else { return };
    let _ = tokio::time::timeout(Duration::from_secs(12), look_up(http, eco, list)).await;
}

async fn look_up(http: &reqwest::Client, eco: &str, list: &mut [Package]) -> anyhow::Result<()> {
    let ask: Vec<usize> = (0..list.len()).filter(|i| list[*i].version.is_some() && list[*i].latest.is_some()).collect();
    for part in ask.chunks(400) {
        let queries: Vec<_> = part
            .iter()
            .flat_map(|i| {
                let p = &list[*i];
                [&p.version, &p.latest].map(|v| serde_json::json!({ "package": { "name": p.id, "ecosystem": eco }, "version": v }))
            })
            .collect();
        let found: Batch = http.post(format!("{API}/querybatch")).json(&serde_json::json!({ "queries": queries })).send().await?.error_for_status()?.json().await?;
        let ids: Vec<Vec<String>> = found.results.into_iter().map(|r| r.vulns.into_iter().map(|v| v.id).collect()).collect();
        if ids.len() != part.len() * 2 {
            anyhow::bail!("OSV answered something unexpected");
        }
        let fixed: Vec<Vec<String>> = part.iter().enumerate().map(|(k, _)| ids[k * 2].iter().filter(|x| !ids[k * 2 + 1].contains(x)).cloned().collect()).collect();
        let details = details(http, fixed.iter().flatten().cloned().collect()).await;
        for (k, i) in part.iter().enumerate() {
            let found = summarise(&fixed[k], &ids[k * 2 + 1], &details);
            // Nothing installs a version reported as malicious unless the user insists.
            list[*i].held |= found.as_ref().is_some_and(|s| s.malicious);
            list[*i].security = found;
        }
    }
    Ok(())
}

async fn details(http: &reqwest::Client, want: HashSet<String>) -> HashMap<String, (Vuln, Vec<String>)> {
    let have: HashMap<_, _> = KNOWN.lock().ok().and_then(|k| k.clone()).unwrap_or_default();
    let missing: Vec<String> = want.into_iter().filter(|id| !have.contains_key(id)).take(300).collect();
    let got: Vec<_> = futures_util::stream::iter(missing)
        .map(|id| async move {
            let d: Detail = http.get(format!("{API}/vulns/{id}")).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
            let severity = d.database_specific["severity"].as_str().unwrap_or("").to_lowercase();
            Some((d.id.clone(), (Vuln { id: d.id, summary: d.summary, severity }, d.aliases)))
        })
        .buffer_unordered(10)
        .collect()
        .await;
    let mut all = have;
    all.extend(got.into_iter().flatten());
    if let Ok(mut k) = KNOWN.lock() {
        *k = Some(all.clone());
    }
    all
}

fn rank(s: &str) -> u8 {
    match s {
        "critical" => 4,
        "high" => 3,
        "moderate" | "medium" => 2,
        "low" => 1,
        _ => 0,
    }
}

/// `fixed` and `latest` are advisory ids. The same problem often has two (GHSA-… and PYSEC-…):
/// they're counted once.
fn summarise(fixed: &[String], latest: &[String], details: &HashMap<String, (Vuln, Vec<String>)>) -> Option<Security> {
    let mut fixes: Vec<Vuln> = vec![];
    let mut seen: HashSet<&str> = HashSet::new();
    // Rated ones first, so the copy that's kept is the one that says how bad it is.
    let mut order: Vec<&String> = fixed.iter().collect();
    order.sort_by_key(|id| std::cmp::Reverse(details.get(*id).map_or(0, |d| rank(&d.0.severity))));
    for id in order {
        let (v, aliases) = details.get(id).cloned().unwrap_or((Vuln { id: id.clone(), summary: String::new(), severity: String::new() }, vec![]));
        let same = seen.contains(id.as_str()) || aliases.iter().any(|a| seen.contains(a.as_str()));
        seen.insert(id);
        if let Some((_, a)) = details.get(id) {
            seen.extend(a.iter().map(String::as_str));
        }
        if !same {
            fixes.push(v);
        }
    }
    let malicious = latest.iter().any(|id| id.starts_with("MAL-"));
    if fixes.is_empty() && !malicious {
        return None;
    }
    let severity = fixes.iter().map(|v| v.severity.clone()).max_by_key(|s| rank(s)).unwrap_or_default();
    Some(Security { fixes, severity, malicious })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_problem_once() {
        let d = |id: &str, sev: &str, al: &[&str]| (id.to_string(), (Vuln { id: id.into(), summary: "x".into(), severity: sev.into() }, al.iter().map(|s| s.to_string()).collect::<Vec<_>>()));
        let details = HashMap::from([d("PYSEC-1", "", &["CVE-1"]), d("GHSA-1", "high", &["CVE-1"]), d("GHSA-2", "low", &[])]);
        let ids = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let s = summarise(&ids(&["PYSEC-1", "GHSA-2", "GHSA-1", "GHSA-9"]), &[], &details).unwrap();
        assert_eq!(s.fixes.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["GHSA-1", "GHSA-2", "GHSA-9"]);
        assert_eq!(s.severity, "high");
        assert_eq!(summarise(&[], &ids(&["GHSA-7"]), &details), None, "nothing the update would fix");
        assert!(summarise(&[], &ids(&["MAL-2025-1"]), &details).unwrap().malicious);
        assert_eq!(ecosystem("brew"), None);
    }

    /// `cargo test -- --ignored osv_live`
    #[tokio::test]
    #[ignore]
    async fn osv_live() {
        let mut l = vec![Package { latest: Some("4.17.21".into()), ..Package::new("lodash", Some("4.17.15".into())) }];
        annotate(&crate::sources::client(), "npm", &mut l).await;
        let s = l[0].security.clone().unwrap();
        println!("{s:?}");
        assert!(s.fixes.iter().any(|v| v.id == "GHSA-35jh-r3h4-6jhm") && s.severity == "high");
    }
}
