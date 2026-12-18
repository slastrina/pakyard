//! Release tags to versions, and which of two versions is newer.
//!
//! Tags come in every shape ("v1.2.3", "release-2024.05.01", "app-v0.9.0-beta.2", "1.2"),
//! so a version is the first run of dot-separated numbers in the tag, plus whatever
//! pre-release suffix follows it. Numbers compare numerically; a pre-release sorts before
//! the same version without one.

use regex::Regex;
use std::cmp::Ordering;
use std::sync::OnceLock;

fn version_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(\d+(?:\.\d+)*)(?:[-_.+]?((?:alpha|beta|rc|pre|preview|dev|nightly|canary|a|b)[.\-_]?\d*)(?:$|[^A-Za-z]))?")
            .unwrap()
    })
}

/// The display version for a tag: the numeric part plus any pre-release suffix.
pub fn from_tag(tag: &str) -> String {
    match version_re().captures(tag) {
        Some(c) => match c.get(2) {
            Some(pre) => format!("{}-{}", &c[1], pre.as_str()),
            None => c[1].to_string(),
        },
        None => tag.trim().to_string(),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Parsed {
    nums: Vec<u64>,
    pre: Option<(u8, u64)>,
}

fn parse(v: &str) -> Option<Parsed> {
    let c = version_re().captures(v)?;
    let nums = c[1].split('.').map(|n| n.parse().unwrap_or(0)).collect();
    let pre = c.get(2).map(|p| {
        let s = p.as_str().to_ascii_lowercase();
        let rank = if s.starts_with("dev") || s.starts_with("nightly") || s.starts_with("canary") {
            0
        } else if s.starts_with("alpha") || s.starts_with('a') {
            1
        } else if s.starts_with("beta") || s.starts_with('b') {
            2
        } else if s.starts_with("pre") {
            3
        } else {
            4 // rc
        };
        let n = s.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
        (rank, n)
    });
    Some(Parsed { nums, pre })
}

pub fn compare(a: &str, b: &str) -> Ordering {
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => {
            let len = a.nums.len().max(b.nums.len());
            for i in 0..len {
                let x = a.nums.get(i).copied().unwrap_or(0);
                let y = b.nums.get(i).copied().unwrap_or(0);
                if x != y {
                    return x.cmp(&y);
                }
            }
            match (a.pre, b.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(x), Some(y)) => x.cmp(&y),
            }
        }
        _ => a.cmp(b),
    }
}

/// True when `latest` is a newer version than `installed`.
pub fn is_newer(latest: &str, installed: &str) -> bool {
    compare(latest, installed) == Ordering::Greater
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        assert_eq!(from_tag("v1.2.3"), "1.2.3");
        assert_eq!(from_tag("release-2024.05.01"), "2024.05.01");
        assert_eq!(from_tag("app-v0.9.0-beta.2"), "0.9.0-beta.2");
        assert_eq!(from_tag("1.2rc1"), "1.2-rc1");
        assert_eq!(from_tag("nightly"), "nightly");
        assert_eq!(from_tag("1.2.3-amd64"), "1.2.3");
    }

    #[test]
    fn ordering() {
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(is_newer("1.2.1", "1.2"));
        assert!(!is_newer("1.2.0", "1.2"));
        assert!(is_newer("1.0.0", "1.0.0-rc.3"));
        assert!(is_newer("1.0.0-rc.3", "1.0.0-beta.9"));
        assert!(is_newer("2.0.0-beta.2", "2.0.0-beta.1"));
        assert!(!is_newer("v1.0.0", "1.0.0"));
    }
}
