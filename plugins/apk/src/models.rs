use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRequest {
    pub path: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageRequest {
    pub package_name: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallResponse {
    /// The APK's package name and version, read from the archive before installing.
    pub package_name: Option<String>,
    pub version_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInfo {
    pub package_name: Option<String>,
    pub version_name: Option<String>,
    /// What Android compares: it refuses to put a lower one over a higher one.
    #[serde(default)]
    pub version_code: u64,
    pub installed: bool,
}

/// What Pakyard was opened for: a shared file's text and name, or a page ("updates").
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Shared {
    pub text: Option<String>,
    pub name: Option<String>,
    pub open: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct InstalledApps {
    pub apps: Vec<InstalledApp>,
}

/// An app on this phone, and the store that installed it ("" when Android doesn't say).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstalledApp {
    pub package_name: String,
    pub label: String,
    pub version_name: String,
    pub version_code: u64,
    pub installer: String,
}
