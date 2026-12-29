//! Android-only helpers for Pakyard: install a downloaded APK through the system
//! installer, and look up the version of an installed package. On other platforms the
//! plugin registers nothing and every call returns [`Error::Unsupported`].

use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

mod error;
mod models;

pub use error::{Error, Result};
pub use models::*;

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use tauri::plugin::PluginHandle;

    pub struct Apk<R: Runtime>(pub PluginHandle<R>);

    impl<R: Runtime> Apk<R> {
        pub fn install(&self, path: &str) -> Result<InstallResponse> {
            Ok(self.0.run_mobile_plugin("install", InstallRequest { path: path.into() })?)
        }
        pub fn package_info(&self, package_name: &str) -> Result<PackageInfo> {
            Ok(self.0.run_mobile_plugin(
                "packageInfo",
                PackageRequest { package_name: package_name.into() },
            )?)
        }
        pub fn archive_info(&self, path: &str) -> Result<PackageInfo> {
            Ok(self.0.run_mobile_plugin("archiveInfo", InstallRequest { path: path.into() })?)
        }
        /// `notify`: whether the check may post notifications (the widget updates either way).
        pub fn schedule_checks(&self, watch_file: &str, hours: u32, enabled: bool, notify: bool) -> Result<()> {
            self.0.run_mobile_plugin::<serde_json::Value>(
                "scheduleChecks",
                serde_json::json!({ "watchFile": watch_file, "hours": hours, "enabled": enabled, "notify": notify }),
            )?;
            Ok(())
        }
        pub fn show_secondary(&self, json: &str) -> Result<bool> {
            let v: serde_json::Value = self.0.run_mobile_plugin("showSecondary", serde_json::json!({ "json": json }))?;
            Ok(v["shown"].as_bool().unwrap_or(false))
        }
        pub fn hide_secondary(&self) -> Result<()> {
            self.0.run_mobile_plugin::<serde_json::Value>("hideSecondary", serde_json::json!({}))?;
            Ok(())
        }
        pub fn open_system_updates(&self) -> Result<()> {
            self.0.run_mobile_plugin::<serde_json::Value>("openSystemUpdates", serde_json::json!({}))?;
            Ok(())
        }
        pub fn can_install(&self) -> Result<bool> {
            let v: serde_json::Value = self.0.run_mobile_plugin("canInstall", serde_json::json!({}))?;
            Ok(v["value"].as_bool().unwrap_or(false))
        }
        pub fn allow_installs(&self) -> Result<()> {
            self.0.run_mobile_plugin::<serde_json::Value>("allowInstalls", serde_json::json!({}))?;
            Ok(())
        }
        pub fn launch(&self, package_name: &str) -> Result<()> {
            self.0.run_mobile_plugin::<serde_json::Value>("launch", serde_json::json!({ "packageName": package_name }))?;
            Ok(())
        }
        pub fn uninstall(&self, package_name: &str) -> Result<()> {
            self.0.run_mobile_plugin::<serde_json::Value>("uninstall", serde_json::json!({ "packageName": package_name }))?;
            Ok(())
        }
        /// Uninstalls, and waits for the answer to Android's question: whether it's gone.
        pub async fn uninstall_wait(&self, package_name: &str) -> Result<bool> {
            let p: PackageInfo = self.0.run_mobile_plugin_async("uninstallWait", PackageRequest { package_name: package_name.into() }).await?;
            Ok(!p.installed)
        }
        /// What Pakyard was opened for, once: a file opened with it or shared to it, or the
        /// page a widget or notification asked for.
        pub fn take_shared(&self) -> Result<Shared> {
            Ok(self.0.run_mobile_plugin("takeShared", serde_json::json!({}))?)
        }
        /// The apps with an update waiting, for the home screen widget.
        pub fn set_waiting(&self, ids: &[String]) -> Result<()> {
            self.0.run_mobile_plugin::<serde_json::Value>("setWaiting", serde_json::json!({ "ids": ids }))?;
            Ok(())
        }
        /// Says a host is limiting requests (at most daily, and not while on screen).
        pub fn notify_limited(&self, host: &str, count: usize, has_token: bool) -> Result<()> {
            self.0.run_mobile_plugin::<serde_json::Value>("notifyLimited", serde_json::json!({ "host": host, "count": count, "hasToken": has_token }))?;
            Ok(())
        }
        /// The apps people installed on this phone (updated system apps included).
        pub fn installed_apps(&self) -> Result<Vec<InstalledApp>> {
            let v: InstalledApps = self.0.run_mobile_plugin("installedApps", serde_json::json!({}))?;
            Ok(v.apps)
        }
        /// Google Play's list of updates, or one app's page.
        pub fn open_play(&self, package_name: Option<&str>) -> Result<()> {
            self.0.run_mobile_plugin::<serde_json::Value>("openPlay", serde_json::json!({ "packageName": package_name.unwrap_or_default() }))?;
            Ok(())
        }
        /// Asks the launcher to add the widget; false when it can't.
        pub fn add_widget(&self) -> Result<bool> {
            let v: serde_json::Value = self.0.run_mobile_plugin("addWidget", serde_json::json!({}))?;
            Ok(v["value"].as_bool().unwrap_or(false))
        }
        /// The text of a content:// file (what the system's file picker returns).
        pub fn read_uri(&self, uri: &str) -> Result<String> {
            let v: serde_json::Value = self.0.run_mobile_plugin("readUri", serde_json::json!({ "path": uri }))?;
            Ok(v["text"].as_str().unwrap_or_default().to_string())
        }
    }
}

#[cfg(not(target_os = "android"))]
mod android {
    use super::*;
    use std::marker::PhantomData;

    pub struct Apk<R: Runtime>(pub PhantomData<fn() -> R>);

    impl<R: Runtime> Apk<R> {
        pub fn install(&self, _path: &str) -> Result<InstallResponse> {
            Err(Error::Unsupported)
        }
        pub fn package_info(&self, _package_name: &str) -> Result<PackageInfo> {
            Err(Error::Unsupported)
        }
        pub fn archive_info(&self, _path: &str) -> Result<PackageInfo> {
            Err(Error::Unsupported)
        }
        pub fn schedule_checks(&self, _watch_file: &str, _hours: u32, _enabled: bool, _notify: bool) -> Result<()> {
            Err(Error::Unsupported)
        }
        pub fn show_secondary(&self, _json: &str) -> Result<bool> {
            Ok(false)
        }
        pub fn hide_secondary(&self) -> Result<()> {
            Ok(())
        }
        pub fn can_install(&self) -> Result<bool> {
            Ok(true)
        }
        pub fn allow_installs(&self) -> Result<()> {
            Ok(())
        }
        pub fn launch(&self, _package_name: &str) -> Result<()> {
            Ok(())
        }
        pub fn uninstall(&self, _package_name: &str) -> Result<()> {
            Ok(())
        }
        pub fn open_system_updates(&self) -> Result<()> {
            Err(Error::Unsupported)
        }
        pub fn take_shared(&self) -> Result<Shared> {
            Ok(Shared::default())
        }
        pub fn set_waiting(&self, _ids: &[String]) -> Result<()> {
            Ok(())
        }
        pub fn notify_limited(&self, _host: &str, _count: usize, _has_token: bool) -> Result<()> {
            Ok(())
        }
        pub fn add_widget(&self) -> Result<bool> {
            Ok(false)
        }
        pub fn installed_apps(&self) -> Result<Vec<InstalledApp>> {
            Err(Error::Unsupported)
        }
        pub fn open_play(&self, _package_name: Option<&str>) -> Result<()> {
            Err(Error::Unsupported)
        }
        pub fn read_uri(&self, _uri: &str) -> Result<String> {
            Err(Error::Unsupported)
        }
    }
}

pub use android::Apk;

pub trait ApkExt<R: Runtime> {
    fn apk(&self) -> &Apk<R>;
}

impl<R: Runtime, T: Manager<R>> ApkExt<R> for T {
    fn apk(&self) -> &Apk<R> {
        self.state::<Apk<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("apk")
        .setup(|app, _api| {
            #[cfg(target_os = "android")]
            let apk = Apk(_api.register_android_plugin("com.iokig.pakyard.apk", "ApkPlugin")?);
            #[cfg(not(target_os = "android"))]
            let apk = Apk::<R>(std::marker::PhantomData);
            app.manage(apk);
            Ok(())
        })
        .build()
}
