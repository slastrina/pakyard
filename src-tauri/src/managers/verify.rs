//! Did the change actually happen? An exit code of 0 only says the command didn't crash:
//! cargo installs nothing and still exits 0 when a crate's programs need a feature, and other
//! tools have their own quiet ways. So after an install or update Pakyard looks again: is the
//! package there, is its version different, is it still out of date. It warns rather than
//! fails, because some managers report versions loosely.

use super::*;

/// Checked before the change: what was out of date, for an "update everything".
pub async fn before(m: &dyn Manager, s: &Scope, upgrade_all: bool) -> Option<Vec<Package>> {
    if !upgrade_all || m.meta().system {
        return None;
    }
    m.outdated(s).await.ok()
}

/// "Foo_Bar" and "foo-bar" are the same Python package, "user/tap/tool" is "tool" in
/// Homebrew's list.
pub fn same_name(a: &str, b: &str) -> bool {
    let norm = |x: &str| x.to_lowercase().replace(['_', '.'], "-");
    let last = |x: &str| if x.starts_with('@') { x.to_string() } else { x.rsplit('/').next().unwrap_or(x).to_string() };
    norm(a) == norm(b) || norm(&last(a)) == norm(&last(b))
}

fn same_version(a: Option<&str>, b: Option<&str>) -> bool {
    matches!((a, b), (Some(x), Some(y)) if x.trim().trim_start_matches('v') == y.trim().trim_start_matches('v'))
}

pub enum Change<'a> {
    Install(&'a Package),
    Upgrade(&'a Package),
    Uninstall(&'a Package),
    UpgradeAll(Option<Vec<Package>>),
}

/// After an "update everything": which of the packages that were out of date updated, and
/// which didn't. None when there's no way to tell.
pub async fn after_all(m: &dyn Manager, s: &Scope, before: &[Package]) -> Option<(Vec<Package>, Vec<Package>)> {
    let after = m.outdated(s).await.ok()?;
    Some(split_updated(before, &after))
}

fn split_updated(before: &[Package], after: &[Package]) -> (Vec<Package>, Vec<Package>) {
    before
        .iter()
        .cloned()
        .partition(|b| !after.iter().any(|a| same_name(&a.id, &b.id) && a.kind == b.kind && same_version(a.version.as_deref(), b.version.as_deref())))
}

/// A warning when the change finished but didn't take, or None when it did (or there's no
/// way to tell).
pub async fn check(m: &dyn Manager, s: &Scope, change: Change<'_>) -> Option<String> {
    if m.meta().system {
        // OS updates finish on restart: the list won't change yet.
        return None;
    }
    match change {
        Change::Install(p) => {
            if let Some(w) = m.after_change(s, p).await {
                return Some(w);
            }
            let list = m.list(s).await.ok()?;
            (!list.iter().any(|x| same_name(&x.id, &p.id) || same_name(&x.name, &p.id)))
                .then(|| format!("{} isn't listed as installed afterwards: check the output above", p.name))
        }
        Change::Uninstall(p) => {
            let list = m.list(s).await.ok()?;
            let kind_ok = |x: &Package| p.kind.is_none() || x.kind.is_none() || x.kind == p.kind || matches!(x.kind.as_deref(), Some("dependency"));
            list.iter()
                .any(|x| x.id == p.id && kind_ok(x))
                .then(|| format!("{} is still listed as installed afterwards: check the output above", p.name))
        }
        Change::Upgrade(p) => {
            if let Some(w) = m.after_change(s, p).await {
                return Some(w);
            }
            let list = m.list(s).await.ok()?;
            let now = list.iter().find(|x| same_name(&x.id, &p.id))?;
            if !same_version(now.version.as_deref(), p.version.as_deref()) {
                return None;
            }
            // Same version: fine if it's no longer out of date (a rebuild, or a version the
            // manager writes differently); a warning if it still is.
            let still = match m.outdated(s).await {
                Ok(out) => out.iter().any(|x| same_name(&x.id, &p.id)),
                Err(_) => p.latest.is_some() && !same_version(p.latest.as_deref(), p.version.as_deref()),
            };
            still.then(|| {
                format!(
                    "{} is still {}: the update finished without changing it. Check the output above.",
                    p.name,
                    p.version.as_deref().unwrap_or("the same version")
                )
            })
        }
        Change::UpgradeAll(before) => {
            let (_, stuck) = after_all(m, s, &before?).await?;
            match stuck.len() {
                0 => None,
                1 => Some(format!("{} is still {}: it didn't update", stuck[0].name, stuck[0].version.as_deref().unwrap_or("out of date"))),
                n => Some(format!(
                    "{n} are still out of date: {}",
                    stuck.iter().take(6).map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ") + if n > 6 { "…" } else { "" }
                )),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_all_says_what_changed() {
        let p = |id: &str, v: &str| Package::new(id, Some(v.into()));
        let (done, stuck) = split_updated(&[p("git", "1"), p("jq", "1"), p("bat", "1")], &[p("jq", "1"), p("bat", "2")]);
        assert_eq!(done.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["git", "bat"]);
        assert_eq!(stuck.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["jq"]);
    }

    #[test]
    fn names_match_loosely() {
        assert!(same_name("Foo_Bar", "foo-bar"));
        assert!(same_name("zope.interface", "zope-interface"));
        assert!(same_name("user/tap/tool", "tool"));
        assert!(same_name("@types/node", "@types/node"));
        assert!(!same_name("@types/node", "node"));
        assert!(!same_name("ripgrep", "ripgrep-all"));
        assert!(same_version(Some("v1.2"), Some("1.2")));
        assert!(!same_version(None, Some("1.2")));
    }
}
