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
        if !w.is_visible().unwrap_or(true) {
            if let Some(s) = app.try_state::<std::sync::Arc<crate::AppState>>() {
                s.opened.notify_one();
            }
        }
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

/// The macOS app menu with ⌘Q rebound: while the tray is on, it hides Pakyard to the menu
/// bar like closing the window does, and only "Quit Pakyard" in the tray menu really quits.
/// (Logging out and shutting down still quit, since they don't go through this item.)
#[cfg(target_os = "macos")]
pub fn app_menu(app: &AppHandle) -> tauri::Result<()> {
    use tauri::menu::MenuItemKind;
    let menu = Menu::default(app)?;
    if let Some(MenuItemKind::Submenu(sub)) = menu.items()?.into_iter().next() {
        for item in sub.items()? {
            if let MenuItemKind::Predefined(p) = &item {
                if p.text()?.starts_with("Quit") {
                    sub.remove(&item)?;
                }
            }
        }
        sub.append(&MenuItem::with_id(app, "app-quit", "Quit Pakyard", true, Some("CmdOrCtrl+Q"))?)?;
    }
    app.set_menu(menu)?;
    app.on_menu_event(|app, e| {
        if e.id().as_ref() == "app-quit" {
            if tray_on(app) {
                hide_main(app);
            } else {
                app.exit(0);
            }
        }
    });
    Ok(())
}

/// Whether Pakyard lives on in the tray when its window goes.
pub fn tray_on(app: &AppHandle) -> bool {
    app.try_state::<std::sync::Arc<crate::AppState>>()
        .and_then(|s| s.store.try_lock().ok().map(|s| s.data.settings.tray))
        .unwrap_or(false)
}

fn menu(app: &AppHandle, s: &Settings) -> tauri::Result<Menu<tauri::Wry>> {
    let n = UPDATE_COUNT.load(std::sync::atomic::Ordering::Relaxed);
    let status = MenuItem::with_id(
        app,
        "status",
        match n {
            0 => "Everything is up to date".to_string(),
            1 => "Review 1 update…".to_string(),
            n => format!("Review {n} updates…"),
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
    // Apps from the launcher that asked to be here, with Open Pakyard above them.
    let mut apps: Vec<MenuItem<tauri::Wry>> = vec![];
    if s.tray_apps {
        for (i, it) in s.launcher.iter().enumerate().filter(|(_, it)| it.menu).take(20) {
            apps.push(MenuItem::with_id(app, format!("launch:{i}"), &it.name, true, None::<&str>)?);
        }
    }
    let (s1, s2, s3, s4) = (
        PredefinedMenuItem::separator(app)?,
        PredefinedMenuItem::separator(app)?,
        PredefinedMenuItem::separator(app)?,
        PredefinedMenuItem::separator(app)?,
    );
    let mut items: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = vec![&status, &open];
    if !apps.is_empty() {
        items.push(&s1);
        items.extend(apps.iter().map(|a| a as &dyn tauri::menu::IsMenuItem<tauri::Wry>));
    }
    items.extend([&s2 as &dyn tauri::menu::IsMenuItem<tauri::Wry>, &check, &settings, &s3, &self_update, &kofi, &s4, &quit]);
    Menu::with_items(app, &items)
}

/// Opens a launcher app from the tray menu; one that's gone shows the launcher instead.
fn launch_item(app: &AppHandle, i: usize) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(key) = crate::read_settings(&app, |s| s.launcher.get(i).map(|x| x.key.clone())).await else { return };
        if crate::open_launcher_item(&app, &key).await.is_err() {
            show_main(&app);
            let _ = app.emit("navigate", "launcher");
        }
    });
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
        // Left click opens the popover; the menu is on right click.
        .show_menu_on_left_click(cfg!(feature = "store"))
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => show_main(app),
            "status" => {
                show_main(app);
                let _ = app.emit("navigate", "updates");
            }
            id if id.starts_with("launch:") => launch_item(app, id["launch:".len()..].parse().unwrap_or(usize::MAX)),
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
            match &e {
                TrayIconEvent::Click { rect, .. } | TrayIconEvent::Enter { rect, .. } | TrayIconEvent::Move { rect, .. } => crate::popover::remember(*rect),
                _ => {}
            }
            if let TrayIconEvent::Click { rect, button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                if cfg!(feature = "store") {
                    show_main(tray.app_handle());
                } else {
                    crate::popover::toggle(tray.app_handle(), Some(rect));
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
