//! Tray icon with Show, Settings and Quit. Owner: foundation.
use crate::model::{EVENT_OPEN_SETTINGS, EVENT_SHOW_SIDEBAR};
use crate::{settings, window};
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};

/// The tray's check mark, so it follows the setting however it was changed.
struct MonitorItem(CheckMenuItem<tauri::Wry>);

pub fn sync_monitor(app: &AppHandle, on: bool) {
    if let Some(item) = app.try_state::<MonitorItem>() {
        let _ = item.0.set_checked(on);
    }
}

fn toggle_monitor(app: &AppHandle) {
    let mut next = settings::current(app);
    next.show_agent_monitor = !next.show_agent_monitor;
    if settings::set_settings(app.clone(), next).is_err() {
        sync_monitor(app, settings::current(app).show_agent_monitor);
    }
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Show", true, None::<&str>)?;
    let on = crate::settings::current(app).show_agent_monitor;
    let monitor = CheckMenuItem::with_id(app, "monitor", "Agent Monitor", true, on, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &monitor, &settings, &quit])?;
    app.manage(MonitorItem(monitor));
    let mut builder = TrayIconBuilder::with_id("tray")
        .tooltip("Token Sidebar")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => {
                window::show(app);
                let _ = app.emit(EVENT_SHOW_SIDEBAR, ());
            }
            "monitor" => toggle_monitor(app),
            "settings" => {
                window::show(app);
                let _ = app.emit(EVENT_OPEN_SETTINGS, ());
            }
            "quit" => {
                crate::monitor::flush(app);
                app.exit(0)
            }
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}
