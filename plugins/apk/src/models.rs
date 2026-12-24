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
