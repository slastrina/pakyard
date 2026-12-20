//! The menu bar / tray popover: a small rounded panel under the icon with what's waiting,
//! Review updates and Open Pakyard, and the apps you chose to keep there. Left click opens
//! it; the plain menu stays on right click (and is all Linux trays offer).

use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, Rect, WebviewUrl, WebviewWindowBuilder};

pub const SIZE: (f64, f64) = (360.0, 500.0);

struct Place {
    rect: Option<Rect>,
    hidden_at: Option<Instant>,
    shown_at: Option<Instant>,
}

static PLACE: Mutex<Place> = Mutex::new(Place { rect: None, hidden_at: None, shown_at: None });

/// What the window last counted, by source, for the popover's summary.
pub static PARTS: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());

/// Made hidden at launch; transparent, so the page's rounded panel is all you see.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let b = WebviewWindowBuilder::new(app, "popover", WebviewUrl::App("popover.html".into()))
        .title("Pakyard")
        .inner_size(SIZE.0, SIZE.1)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .accept_first_mouse(true)
        .visible(false);
    #[cfg(target_os = "macos")]
    let b = {
        use tauri::utils::config::WindowEffectsConfig;
        use tauri::window::{Effect, EffectState};
        b.effects(WindowEffectsConfig { effects: vec![Effect::Popover], state: Some(EffectState::Active), radius: Some(14.0), color: None, ..Default::default() })
    };
    #[cfg(not(target_os = "macos"))]
    let b = b.shadow(false);
    let w = b.build()?;
    let _ = w.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
    Ok(())
}

pub fn remember(rect: Rect) {
    PLACE.lock().unwrap_or_else(|e| e.into_inner()).rect = Some(rect);
}

/// Hidden when it loses focus; a click on the icon right after that shouldn't reopen it.
pub fn blurred(app: &AppHandle) {
    // macOS can take focus back for a moment while the panel appears: not a click away.
    if PLACE.lock().unwrap_or_else(|e| e.into_inner()).shown_at.is_some_and(|t| t.elapsed() < Duration::from_millis(400)) {
        return;
    }
    if let Some(w) = app.get_webview_window("popover") {
        let _ = w.hide();
    }
    PLACE.lock().unwrap_or_else(|e| e.into_inner()).hidden_at = Some(Instant::now());
}

/// The page asks for the height its content needs; placement follows (a bottom taskbar
/// keeps the panel's bottom edge by the icon).
pub fn fit(app: &AppHandle, height: f64) {
    let Some(w) = app.get_webview_window("popover") else { return };
    let h = height.clamp(260.0, 720.0);
    let _ = w.set_size(tauri::LogicalSize::new(SIZE.0, h));
    let rect = PLACE.lock().unwrap_or_else(|e| e.into_inner()).rect;
    place(app, &w, rect);
}

pub fn hide(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("popover") {
        let _ = w.hide();
    }
}

/// Shows the popover at the tray icon, or hides it if it's showing.
pub fn toggle(app: &AppHandle, rect: Option<Rect>) {
    let Some(w) = app.get_webview_window("popover") else { return };
    if w.is_visible().unwrap_or(false) {
        let _ = w.hide();
        return;
    }
    if PLACE.lock().unwrap_or_else(|e| e.into_inner()).hidden_at.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
        return;
    }
    let anchor = rect.or_else(|| PLACE.lock().unwrap_or_else(|e| e.into_inner()).rect);
    place(app, &w, anchor);
    let _ = app.emit_to("popover", "popover-show", ());
    PLACE.lock().unwrap_or_else(|e| e.into_inner()).shown_at = Some(Instant::now());
    let _ = w.show();
    let _ = w.set_focus();
}

/// Under the icon on the menu bar of the screen it was clicked on, inside its work area.
#[cfg(target_os = "macos")]
fn place(app: &AppHandle, w: &tauri::WebviewWindow, rect: Option<Rect>) {
    // Screens share one space in points, but the icon's rect is in pixels at its own screen's
    // scale: find the icon's screen by trying each one's scale, then place in points.
    let mons = app.available_monitors().unwrap_or_default();
    let pt = |m: &tauri::Monitor| m.position().to_logical::<f64>(m.scale_factor());
    let icon = rect.and_then(|r| {
        mons.iter().find_map(|m| {
            let s = m.scale_factor();
            let (p, sz) = (r.position.to_logical::<f64>(s), r.size.to_logical::<f64>(s));
            let (o, size) = (pt(m), m.size().to_logical::<f64>(s));
            let (cx, cy) = (p.x + sz.width / 2.0, p.y + sz.height / 2.0);
            (cx >= o.x && cx < o.x + size.width && cy >= o.y && cy < o.y + size.height).then(|| (m.clone(), p, sz))
        })
    });
    let Some(mon) = icon.as_ref().map(|(m, ..)| m.clone()).or_else(|| app.primary_monitor().ok().flatten()) else { return };
    let s = mon.scale_factor();
    let wa = mon.work_area();
    let (x0, y0) = (wa.position.x as f64 / s, wa.position.y as f64 / s);
    let x1 = x0 + wa.size.width as f64 / s;
    let size = w.outer_size().unwrap_or_default().to_logical::<f64>(w.scale_factor().unwrap_or(1.0));
    let margin = 8.0;
    let (x, y) = match icon {
        Some((_, p, sz)) => {
            let x = (p.x + sz.width / 2.0 - size.width / 2.0).clamp(x0 + margin, (x1 - size.width - margin).max(x0));
            (x, (p.y + sz.height + 4.0).max(y0 + 4.0))
        }
        None => (x1 - size.width - margin, y0 + 4.0),
    };
    let _ = w.set_position(tauri::LogicalPosition::new(x, y));
}

/// Under the icon on a top panel, above it on a bottom taskbar (Windows), inside the work area.
#[cfg(not(target_os = "macos"))]
fn place(app: &AppHandle, w: &tauri::WebviewWindow, rect: Option<Rect>) {
    let mon = match rect {
        Some(r) => {
            let p = r.position.to_physical::<f64>(1.0);
            app.monitor_from_point(p.x, p.y).ok().flatten()
        }
        None => None,
    }
    .or_else(|| app.primary_monitor().ok().flatten());
    let Some(mon) = mon else { return };
    let (wa, scale) = (*mon.work_area(), mon.scale_factor());
    let size = w.outer_size().unwrap_or_default();
    let (pw, ph) = (size.width as f64, size.height as f64);
    let margin = 8.0 * scale;
    let (x0, y0) = (wa.position.x as f64, wa.position.y as f64);
    let (x1, y1) = (x0 + wa.size.width as f64, y0 + wa.size.height as f64);
    let (x, y) = match rect {
        Some(r) => {
            let (pos, sz) = (r.position.to_physical::<f64>(scale), r.size.to_physical::<f64>(scale));
            let below = pos.y < y0 + (y1 - y0) / 2.0;
            let x = (pos.x + sz.width / 2.0 - pw / 2.0).clamp(x0 + margin, (x1 - pw - margin).max(x0));
            let y = if below { (pos.y + sz.height + 4.0 * scale).max(y0 + 4.0 * scale) } else { (pos.y - ph - margin).min(y1 - ph - margin) };
            (x, y)
        }
        None => (x1 - pw - margin, y1 - ph - margin),
    };
    let _ = w.set_position(tauri::PhysicalPosition::new(x.round() as i32, y.round() as i32));
}

// ── App icons ───────────────────────────────────────────────────────────────────────

/// An installed app's icon as a PNG data URL, cached by path. macOS reads the bundle's
/// .icns through `sips`; Linux finds the .desktop entry's Icon in the usual theme folders.
pub fn icon(path: &str) -> Option<String> {
    use base64::Engine;
    let dir = crate::catalog::icon_dir();
    let key = crate::catalog::short_hash(path);
    let png = dir.join(format!("{key}.png"));
    if !png.exists() {
        let _ = std::fs::create_dir_all(&dir);
        let src = icon_file(std::path::Path::new(path))?;
        if cfg!(target_os = "macos") {
            let ok = std::process::Command::new("/usr/bin/sips")
                .args(["-s", "format", "png", "--resampleHeightWidthMax", "96"])
                .arg(&src)
                .arg("--out")
                .arg(&png)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                return None;
            }
        } else if src.extension().is_some_and(|x| x == "png") {
            std::fs::copy(&src, &png).ok()?;
        } else if src.extension().is_some_and(|x| x == "svg") {
            let svg = std::fs::read(&src).ok()?;
            return Some(format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(svg)));
        } else {
            return None;
        }
    }
    let bytes = std::fs::read(&png).ok()?;
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

fn icon_file(p: &std::path::Path) -> Option<std::path::PathBuf> {
    if p.extension().is_some_and(|x| x == "app") {
        let plist = std::fs::read_to_string(p.join("Contents/Info.plist")).ok()?;
        // CFBundleIconFile, read from the XML plist without a parser.
        let after = plist.split("<key>CFBundleIconFile</key>").nth(1)?;
        let name = after.split("<string>").nth(1)?.split("</string>").next()?.trim().to_string();
        let name = if name.ends_with(".icns") { name } else { format!("{name}.icns") };
        let f = p.join("Contents/Resources").join(name);
        return f.exists().then_some(f);
    }
    if p.extension().is_some_and(|x| x == "desktop") {
        let text = std::fs::read_to_string(p).ok()?;
        let icon = text.lines().find_map(|l| l.strip_prefix("Icon="))?.trim().to_string();
        if icon.starts_with('/') {
            return Some(std::path::PathBuf::from(icon)).filter(|f| f.exists());
        }
        let home = crate::platform::home_dir().unwrap_or_default();
        let roots = [
            "/usr/share/icons/hicolor".to_string(),
            format!("{home}/.local/share/icons/hicolor"),
            "/var/lib/flatpak/exports/share/icons/hicolor".to_string(),
            format!("{home}/.local/share/flatpak/exports/share/icons/hicolor"),
        ];
        for root in &roots {
            for size in ["128x128", "96x96", "256x256", "64x64", "512x512", "48x48"] {
                let f = std::path::Path::new(root).join(size).join("apps").join(format!("{icon}.png"));
                if f.exists() {
                    return Some(f);
                }
            }
            let f = std::path::Path::new(root).join("scalable/apps").join(format!("{icon}.svg"));
            if f.exists() {
                return Some(f);
            }
        }
        let f = std::path::Path::new("/usr/share/pixmaps").join(format!("{icon}.png"));
        return f.exists().then_some(f);
    }
    None
}
