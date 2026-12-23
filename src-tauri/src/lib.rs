//! Wiring only.
mod activity;
mod agents;
mod alerts;
mod connection;
mod icons;
mod limits;
mod logs;
mod model;
mod monitor;
mod refresh;
mod sessions;
mod settings;
mod shortcuts;
mod tray;
mod window;

pub use limits::{run_statusline, STATUSLINE_FLAG};
use tauri_plugin_autostart::MacosLauncher;

pub fn run() {
    tauri::Builder::default()
        // Must be first: a second launch focuses the running instance and exits.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            window::show(app);
        }))
        .plugin(tauri_plugin_notification::init())
        // Registered but never enabled here; the user's "start with Windows" toggle decides.
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .invoke_handler(tauri::generate_handler![
            refresh::get_snapshot,
            refresh::open_project,
            settings::get_settings,
            settings::set_settings,
            connection::connect_usage,
            connection::disconnect_usage,
            window::set_window_shape,
            window::set_shortcuts_window_shape,
            shortcuts::get_shortcuts,
            shortcuts::launch_shortcut,
            shortcuts::open_shortcut_location,
            shortcuts::save_shortcuts_config,
            shortcuts::tidy_desktop,
            shortcuts::restore_desktop,
            agents::get_agents,
            monitor::set_monitor_size,
            monitor::save_monitor_state,
            monitor::get_monitor_state,
            monitor::start_monitor_drag,
            monitor::begin_monitor_resize,
            monitor::update_monitor_resize,
            monitor::end_monitor_resize,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            // Settings first: other modules read it through settings::current.
            settings::setup(&handle)?;
            window::setup(&handle)?;
            refresh::setup(&handle)?;
            shortcuts::setup(&handle)?;
            tray::setup(&handle)?;
            monitor::setup(&handle)?;
            agents::setup(&handle)?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Token Sidebar");
}
