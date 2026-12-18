//! The desktop extras: the menu bar / system tray icon with its menu, starting at login, and
//! keeping Pakyard running in the tray when its window closes.

use crate::store::Settings;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Runtime};

pub const KOFI: &str = "https://ko-fi.com/slastrina";
pub const HIDDEN_ARG: &str = "--hidden";

/// How many updates the window last counted (apps + every package manager), for the tray.
pub static UPDATE_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
}

pub fn hide_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    // In the menu bar only: no Dock icon while the window is away.
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
}

fn menu(app: &AppHandle, s: &Settings) -> tauri::Result<Menu<tauri::Wry>> {
    let n = UPDATE_COUNT.load(std::sync::atomic::Ordering::Relaxed);
    let status = MenuItem::with_id(
        app,
        "status",
        match n {
            0 => "Everything is up to date".to_string(),
            1 => "1 update waiting".to_string(),
            n => format!("{n} updates waiting"),
        },
        n > 0,
        None::<&str>,
    )?;
    let open = MenuItem::with_id(app, "open", "Open Pakyard", true, None::<&str>)?;
    let check = MenuItem::with_id(app, "check", "Check for updates now", true, None::<&str>)?;
    let mine = crate::updates::is_newer(&s.update_latest, crate::updates::CURRENT);
    let self_update = MenuItem::with_id(
        app,
        "self-update",
        if mine { format!("Pakyard {} is out", s.update_latest) } else { format!("Pakyard {}", crate::updates::CURRENT) },
        mine,
        None::<&str>,
    )?;
    let kofi = MenuItem::with_id(app, "kofi", "Support Pakyard on Ko-fi", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Pakyard", true, None::<&str>)?;
    Menu::with_items(
        app,
        &[
            &status,
            &PredefinedMenuItem::separator(app)?,
            &open,
            &check,
            &settings,
            &PredefinedMenuItem::separator(app)?,
            &self_update,
            &kofi,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )
}

fn tray_icon_image() -> tauri::image::Image<'static> {
    // macOS gets a monochrome template that follows the menu bar's colour; elsewhere the
    // full-colour crate.
    #[cfg(target_os = "macos")]
    let bytes: &[u8] = include_bytes!("../icons/tray-template.png");
    #[cfg(not(target_os = "macos"))]
    let bytes: &[u8] = include_bytes!("../icons/tray.png");
    tauri::image::Image::from_bytes(bytes).expect("tray icon").to_owned()
}

pub fn create_tray(app: &AppHandle, s: &Settings) -> tauri::Result<TrayIcon> {
    let builder = TrayIconBuilder::with_id("pakyard");
    #[cfg(target_os = "macos")]
    let builder = builder.icon_templated(tray_icon_image());
    #[cfg(not(target_os = "macos"))]
    let builder = builder.icon(tray_icon_image());
    let tray = builder
        .tooltip("Pakyard")
        .menu(&menu(app, s)?)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" | "status" => show_main(app),
            "settings" => {
                show_main(app);
                let _ = app.emit("navigate", "settings");
            }
            "check" => {
                show_main(app);
                let _ = app.emit("navigate", "check");
            }
            "self-update" => {
                show_main(app);
                let _ = app.emit("navigate", "settings");
            }
            "kofi" => {
                use tauri_plugin_opener::OpenerExt;
                let _ = app.opener().open_url(KOFI, None::<&str>);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            // Windows and Linux: a left click opens the window; the menu is on right click.
            if !cfg!(target_os = "macos") {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    show_main(tray.app_handle());
                }
            }
        })
        .build(app)?;
    tray.set_visible(s.tray)?;
    Ok(tray)
}

/// Bring the tray's menu, count and visibility in line with the settings.
pub fn refresh_tray(app: &AppHandle, s: &Settings) {
    let Some(tray) = app.tray_by_id("pakyard") else { return };
    let _ = tray.set_visible(s.tray);
    if let Ok(m) = menu(app, s) {
        let _ = tray.set_menu(Some(m));
    }
    let n = UPDATE_COUNT.load(std::sync::atomic::Ordering::Relaxed);
    // The count beside the icon (macOS shows a title; elsewhere the tooltip says it).
    #[cfg(target_os = "macos")]
    let _ = tray.set_title(if n > 0 { Some(n.to_string()) } else { None });
    let _ = tray.set_tooltip(Some(if n > 0 { format!("Pakyard: {n} updates") } else { "Pakyard".into() }));
}

pub fn set_autostart(app: &AppHandle, on: bool) {
    use tauri_plugin_autostart::ManagerExt;
    if cfg!(feature = "store") {
        return; // sandboxed builds can't write a LaunchAgent
    }
    let l = app.autolaunch();
    let now = l.is_enabled().unwrap_or(false);
    if on && !now {
        let _ = l.enable();
    } else if !on && now {
        let _ = l.disable();
    }
}

/// Launched at login with the tray on: start in the menu bar without a window.
pub fn started_hidden() -> bool {
    std::env::args().any(|a| a == HIDDEN_ARG)
}
