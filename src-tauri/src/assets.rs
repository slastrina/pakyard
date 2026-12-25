//! Picking the release asset that installs on this machine.
//!
//! Every asset gets a score from its file type and the OS and CPU words in its name. Assets
//! for another OS, checksums and signatures score nothing and are left out. The user can
//! always override the pick with a filter (a regular expression over asset names).

use crate::platform::{Arch, Os, Platform};
use crate::sources::Asset;
use regex::Regex;

const SKIP_SUFFIXES: &[&str] = &[
    ".sig", ".asc", ".sha256", ".sha512", ".sha1", ".md5", ".txt", ".json", ".yml", ".yaml",
    ".blockmap", ".sbom", ".pem", ".minisig", ".spdx", ".intoto.jsonl", ".b3",
];

fn has_word(name: &str, words: &[&str]) -> bool {
    // Split on anything that isn't a letter or digit, so "darwin" in "app-darwin-arm64.tar.gz"
    // matches but "win" inside "darwin" does not.
    let tokens: Vec<&str> = name.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    words.iter().any(|w| {
        if w.contains(|c: char| !c.is_ascii_alphanumeric()) {
            name.contains(w)
        } else {
            tokens.iter().any(|t| t == w)
        }
    })
}

const MAC: &[&str] = &["mac", "macos", "darwin", "osx", "apple", "macosx"];
const WIN: &[&str] = &["win", "windows", "win64", "win32", "msvc"];
const LINUX: &[&str] = &["linux", "appimage", "gnu", "musl", "ubuntu", "debian", "fedora"];
const ANDROID: &[&str] = &["android"];

fn os_words(os: Os) -> &'static [&'static str] {
    match os {
        Os::Macos => MAC,
        Os::Windows => WIN,
        Os::Linux => LINUX,
        Os::Android => ANDROID,
    }
}

/// Points for the file type on this OS, or None when it can't be installed here.
fn kind_score(os: Os, name: &str) -> Option<i32> {
    let ends = |s: &str| name.ends_with(s);
    match os {
        Os::Macos => {
            if ends(".dmg") {
                Some(60)
            } else if ends(".pkg") {
                Some(50)
            } else if ends(".app.zip") || ends(".app.tar.gz") {
                Some(45)
            } else if ends(".zip") || ends(".tar.gz") || ends(".tgz") || ends(".tar.xz") {
                Some(15)
            } else {
                None
            }
        }
        Os::Windows => {
            if ends(".msi") {
                Some(55)
            } else if ends("setup.exe") || ends("installer.exe") {
                Some(60)
            } else if ends(".exe") {
                Some(45)
            } else if ends(".msix") || ends(".msixbundle") || ends(".appx") {
                Some(40)
            } else if ends(".zip") || ends(".7z") {
                Some(15)
            } else {
                None
            }
        }
        Os::Linux => {
            if ends(".appimage") {
                Some(60)
            } else if ends(".deb") {
                Some(if crate::platform::find_program("dpkg").is_some() { 58 } else { 5 })
            } else if ends(".rpm") {
                Some(if crate::platform::find_program("rpm").is_some()
                    && crate::platform::find_program("dpkg").is_none()
                {
                    58
                } else {
                    5
                })
            } else if ends(".flatpak") {
                Some(40)
            } else if ends(".tar.gz") || ends(".tgz") || ends(".tar.xz") || ends(".tar.zst") || ends(".zip") {
                Some(15)
            } else {
                None
            }
        }
        Os::Android => ends(".apk").then_some(60),
    }
}

fn arch_score(arch: Arch, name: &str) -> i32 {
    let x64 = has_word(name, &["x86_64", "x64", "amd64", "x86-64", "intel", "win64", "64bit"]);
    let arm64 = has_word(name, &["arm64", "aarch64", "arm64-v8a", "armv8", "apple-silicon"]);
    let arm32 = has_word(name, &["armv7", "armv7l", "armhf", "armeabi-v7a", "armeabi", "arm"]) && !arm64;
    let x86 = has_word(name, &["i386", "i686", "x86", "win32", "ia32", "32bit"]) && !x64;
    let universal = has_word(name, &["universal", "universal2", "all", "noarch"]);
    let mine = match arch {
        Arch::X86_64 => x64,
        Arch::Aarch64 => arm64,
        Arch::Arm => arm32,
        Arch::X86 => x86,
    };
    let other = match arch {
        Arch::X86_64 => arm64 || arm32 || x86,
        Arch::Aarch64 => x64 || arm32 || x86,
        Arch::Arm => x64 || arm64 || x86,
        Arch::X86 => x64 || arm64 || arm32,
    };
    if mine {
        30
    } else if universal {
        25
    } else if other {
        -80
    } else {
        // No arch in the name: usually a build for every CPU (or the only one there is).
        10
    }
}

/// Score an asset for a platform; None means it doesn't install there.
pub fn score(p: Platform, asset_name: &str) -> Option<i32> {
    let name = asset_name.to_ascii_lowercase();
    if SKIP_SUFFIXES.iter().any(|s| name.ends_with(s)) || name.contains("source") || name.contains("debug-symbols") {
        return None;
    }
    let mut score = kind_score(p.os, &name)?;
    let mentions_mine = has_word(&name, os_words(p.os));
    let mentions_other = [Os::Macos, Os::Windows, Os::Linux, Os::Android]
        .into_iter()
        .filter(|o| *o != p.os)
        .any(|o| has_word(&name, os_words(o)));
    // The installer type already says the OS for dmg/msi/exe/apk/AppImage/deb; generic
    // archives must name the OS.
    let generic_archive = score <= 15;
    if mentions_other && !mentions_mine {
        return None;
    }
    if generic_archive && !mentions_mine {
        return None;
    }
    if mentions_mine {
        score += 15;
    }
    score += arch_score(p.arch, &name);
    (score > 0).then_some(score)
}

/// The installable assets, best first. `filter` (a regex over names) narrows them.
pub fn rank(p: Platform, assets: &[Asset], filter: Option<&str>) -> Vec<(Asset, i32)> {
    let re = filter.filter(|f| !f.trim().is_empty()).and_then(|f| Regex::new(&format!("(?i){f}")).ok());
    let mut out: Vec<(Asset, i32)> = assets
        .iter()
        .filter(|a| re.as_ref().map_or(true, |re| re.is_match(&a.name)))
        .filter_map(|a| {
            let s = score(p, &a.name);
            // A filter is the user saying "this one": keep matches even if unscored.
            match (s, re.is_some()) {
                (Some(s), _) => Some((a.clone(), s)),
                (None, true) => Some((a.clone(), 1)),
                _ => None,
            }
        })
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best(os: Os, arch: Arch, names: &[&str]) -> Option<String> {
        let assets: Vec<Asset> = names
            .iter()
            .map(|n| Asset { name: n.to_string(), url: String::new(), size: 0, sha256: None })
            .collect();
        rank(Platform { os, arch }, &assets, None).first().map(|(a, _)| a.name.clone())
    }

    const TAURI: &[&str] = &[
        "Slotload_0.1.4_aarch64.dmg",
        "Slotload_0.1.4_x64.dmg",
        "Slotload_0.1.4_x64-setup.exe",
        "Slotload_0.1.4_x64_en-US.msi",
        "Slotload_0.1.4_amd64.AppImage",
        "Slotload_0.1.4_amd64.deb",
        "Slotload_0.1.4_aarch64.AppImage",
        "Slotload_0.1.4_x64-setup.exe.sig",
        "latest.json",
    ];

    #[test]
    fn picks_tauri_bundles() {
        assert_eq!(best(Os::Macos, Arch::Aarch64, TAURI).unwrap(), "Slotload_0.1.4_aarch64.dmg");
        assert_eq!(best(Os::Macos, Arch::X86_64, TAURI).unwrap(), "Slotload_0.1.4_x64.dmg");
        assert_eq!(best(Os::Windows, Arch::X86_64, TAURI).unwrap(), "Slotload_0.1.4_x64-setup.exe");
        assert_eq!(best(Os::Linux, Arch::Aarch64, TAURI).unwrap(), "Slotload_0.1.4_aarch64.AppImage");
        assert_eq!(best(Os::Android, Arch::Aarch64, TAURI), None);
    }

    #[test]
    fn picks_go_style_archives() {
        let names = [
            "tool_1.0_darwin_arm64.tar.gz",
            "tool_1.0_darwin_amd64.tar.gz",
            "tool_1.0_linux_amd64.tar.gz",
            "tool_1.0_windows_amd64.zip",
            "checksums.txt",
        ];
        assert_eq!(best(Os::Macos, Arch::Aarch64, &names).unwrap(), "tool_1.0_darwin_arm64.tar.gz");
        assert_eq!(best(Os::Windows, Arch::X86_64, &names).unwrap(), "tool_1.0_windows_amd64.zip");
        assert_eq!(best(Os::Linux, Arch::X86_64, &names).unwrap(), "tool_1.0_linux_amd64.tar.gz");
    }

    #[test]
    fn picks_android_abi() {
        let names = ["app-armeabi-v7a-release.apk", "app-arm64-v8a-release.apk", "app-x86_64-release.apk", "app-release.apk"];
        assert_eq!(best(Os::Android, Arch::Aarch64, &names).unwrap(), "app-arm64-v8a-release.apk");
        assert_eq!(best(Os::Android, Arch::X86_64, &names).unwrap(), "app-x86_64-release.apk");
    }

    #[test]
    fn darwin_is_not_windows() {
        assert!(score(Platform { os: Os::Windows, arch: Arch::X86_64 }, "tool-darwin-x64.zip").is_none());
    }
}
