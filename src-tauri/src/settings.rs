//! Persists settings (JSON in the app config dir), validates at the boundary,
//! applies "start with Windows" through the autostart plugin, and emits `settings-changed`.
//!
//! The startup entry is touched only when the user changes the toggle through `set_settings`.
//! Loading a file never enables or disables it.
use crate::model::{Settings, EVENT_SETTINGS_CHANGED};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::ManagerExt;

const FILE_NAME: &str = "settings.json";

static CURRENT: Mutex<Option<Settings>> = Mutex::new(None);

/// The file as found on disk. Unlike the contract type it ignores unknown keys and fills missing ones,
/// so a file written by version 0.1 (budgets, currency) keeps the choices that still exist.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    alerts_enabled: Option<bool>,
    start_with_windows: Option<bool>,
    open_on_hover: Option<bool>,
    show_agent_monitor: Option<bool>,
    monitor_in_background: Option<bool>,
}

impl From<Stored> for Settings {
    fn from(s: Stored) -> Self {
        let d = Settings::default();
        Settings {
            alerts_enabled: s.alerts_enabled.unwrap_or(d.alerts_enabled),
            start_with_windows: s.start_with_windows.unwrap_or(d.start_with_windows),
            open_on_hover: s.open_on_hover.unwrap_or(d.open_on_hover),
            show_agent_monitor: s.show_agent_monitor.unwrap_or(d.show_agent_monitor),
            monitor_in_background: s.monitor_in_background.unwrap_or(d.monitor_in_background),
        }
    }
}

/// What reading the settings file produced.
#[derive(Debug, PartialEq)]
pub enum Loaded {
    /// No file yet: first launch.
    Missing(Settings),
    Ok(Settings),
    /// The file was unreadable or invalid. It was moved to `backup` and defaults are in use.
    Corrupt { settings: Settings, backup: Option<PathBuf> },
}

impl Loaded {
    pub fn into_settings(self) -> Settings {
        match self {
            Loaded::Missing(s) | Loaded::Ok(s) | Loaded::Corrupt { settings: s, .. } => s,
        }
    }
}

/// Pure file logic. A corrupt file is kept as `<name>.corrupt-<unix seconds>.bak` and never overwritten.
pub fn load_from(path: &Path) -> Loaded {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Missing(Settings::default()),
        Err(_) => return quarantine(path),
    };
    match serde_json::from_str::<Stored>(&text) {
        Ok(s) => Loaded::Ok(s.into()),
        Err(_) => quarantine(path),
    }
}

fn quarantine(path: &Path) -> Loaded {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or(FILE_NAME);
    let backup = path.with_file_name(format!("{name}.corrupt-{secs}.bak"));
    let backup = std::fs::rename(path, &backup).ok().map(|_| backup);
    Loaded::Corrupt { settings: Settings::default(), backup }
}

pub fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    let mut fields = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&bytes)
            .map_err(|e| format!("Could not parse existing preferences: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(format!("Could not read existing preferences: {e}")),
    };
    fields.insert("alertsEnabled".into(), settings.alerts_enabled.into());
    fields.insert("startWithWindows".into(), settings.start_with_windows.into());
    fields.insert("openOnHover".into(), settings.open_on_hover.into());
    fields.insert("monitorInBackground".into(), settings.monitor_in_background.into());
    fields.insert("showAgentMonitor".into(), settings.show_agent_monitor.into());
    write_json_atomic(path, &fields)
}

/// Atomic write: write a sibling temp file, flush it to disk, then rename over the target.
pub fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().ok_or("Settings path has no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create settings folder: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let mut f = std::fs::File::create(&tmp).map_err(|e| format!("Could not write settings: {e}"))?;
    f.write_all(json.as_bytes()).map_err(|e| format!("Could not write settings: {e}"))?;
    f.sync_all().map_err(|e| format!("Could not write settings: {e}"))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Could not save settings: {e}")
    })
}

pub fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map_err(|e| e.to_string())
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(config_dir(app)?.join(FILE_NAME))
}

/// Load persisted settings into memory. Safe to call more than once.
pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let _ = current(app);
    Ok(())
}

/// Current settings, for every other Rust module.
pub fn current(app: &AppHandle) -> Settings {
    let mut guard = CURRENT.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(s) = guard.as_ref() {
        return s.clone();
    }
    let loaded = match settings_path(app) {
        Ok(p) => load_from(&p).into_settings(),
        Err(_) => Settings::default(),
    };
    *guard = Some(loaded.clone());
    loaded
}

#[tauri::command]
pub fn get_settings(app: AppHandle) -> Result<Settings, String> {
    Ok(current(&app))
}

/// Apply the startup toggle if the user changed it, persist, emit, return the stored value.
#[tauri::command]
pub fn set_settings(app: AppHandle, settings: Settings) -> Result<Settings, String> {
    let previous = current(&app);
    if settings.start_with_windows != previous.start_with_windows {
        apply_autostart(&app, settings.start_with_windows)?;
    }
    save_to(&settings_path(&app)?, &settings)?;
    *CURRENT.lock().unwrap_or_else(|p| p.into_inner()) = Some(settings.clone());
    if previous.show_agent_monitor != settings.show_agent_monitor || previous.monitor_in_background != settings.monitor_in_background {
        crate::monitor::apply_visibility(&app, settings.show_agent_monitor);
    }
    let _ = app.emit(EVENT_SETTINGS_CHANGED, &settings);
    Ok(settings)
}

fn apply_autostart(app: &AppHandle, on: bool) -> Result<(), String> {
    let manager = app.autolaunch();
    let result = if on { manager.enable() } else { manager.disable() };
    result.map_err(|e| format!("Could not change start with Windows: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn sample() -> Settings {
        Settings { alerts_enabled: false, start_with_windows: true, open_on_hover: false, show_agent_monitor: false, monitor_in_background: false }
    }

    #[test]
    fn first_launch_gives_defaults_and_writes_nothing() {
        let d = dir();
        let p = d.path().join("settings.json");
        assert_eq!(load_from(&p), Loaded::Missing(Settings::default()));
        assert!(!p.exists());
    }

    #[test]
    fn saved_settings_load_back_identical() {
        let d = dir();
        let p = d.path().join("nested").join("settings.json");
        save_to(&p, &sample()).unwrap();
        assert_eq!(load_from(&p), Loaded::Ok(sample()));
    }

    #[test]
    fn save_replaces_existing_file_and_leaves_no_temp() {
        let d = dir();
        let p = d.path().join("settings.json");
        save_to(&p, &Settings::default()).unwrap();
        save_to(&p, &sample()).unwrap();
        assert_eq!(load_from(&p), Loaded::Ok(sample()));
        let count = std::fs::read_dir(d.path()).unwrap().count();
        assert_eq!(count, 1);
    }

    #[test]
    fn garbage_file_is_kept_as_backup_and_defaults_used() {
        let d = dir();
        let p = d.path().join("settings.json");
        std::fs::write(&p, "{ not json").unwrap();
        let Loaded::Corrupt { settings, backup } = load_from(&p) else { panic!("expected corrupt") };
        assert_eq!(settings, Settings::default());
        let backup = backup.expect("backup path");
        assert_eq!(std::fs::read_to_string(backup).unwrap(), "{ not json");
        assert!(!p.exists());
    }

    #[test]
    fn version_0_1_file_keeps_the_choices_that_still_exist() {
        let d = dir();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"usdToPhp":58.0,"view":"projects","budgetsUsd":{},"alertsEnabled":false,"startWithWindows":true}"#).unwrap();
        assert_eq!(load_from(&p), Loaded::Ok(Settings { open_on_hover: true, show_agent_monitor: true, ..sample() }));
        save_to(&p, &sample()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(saved["view"], "projects");
        assert_eq!(load_from(&p), Loaded::Ok(sample()));
    }

    #[test]
    fn file_without_open_on_hover_keeps_hover_and_its_other_choices() {
        let d = dir();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"alertsEnabled":false,"startWithWindows":true}"#).unwrap();
        assert_eq!(load_from(&p), Loaded::Ok(Settings { alerts_enabled: false, start_with_windows: true, open_on_hover: true, show_agent_monitor: true, monitor_in_background: false }));
    }

    #[test]
    fn a_file_without_the_monitor_toggle_shows_it_and_a_hidden_monitor_stays_hidden() {
        let d = dir();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"alertsEnabled":true,"startWithWindows":false,"openOnHover":true}"#).unwrap();
        assert_eq!(load_from(&p), Loaded::Ok(Settings::default()));
        let hidden = Settings { show_agent_monitor: false, ..Settings::default() };
        save_to(&p, &hidden).unwrap();
        assert_eq!(load_from(&p), Loaded::Ok(hidden));
    }

    #[test]
    fn background_mode_is_opt_in_and_survives_reload() {
        let d = dir();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"showAgentMonitor":true}"#).unwrap();
        assert_eq!(load_from(&p), Loaded::Ok(Settings::default()));
        let background = Settings { monitor_in_background: true, ..Settings::default() };
        save_to(&p, &background).unwrap();
        assert_eq!(load_from(&p), Loaded::Ok(background));
    }

    #[test]
    fn wrong_type_counts_as_corrupt() {
        let d = dir();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"alertsEnabled":"yes"}"#).unwrap();
        assert!(matches!(load_from(&p), Loaded::Corrupt { .. }));
    }

    #[test]
    fn corrupt_then_save_keeps_the_backup() {
        let d = dir();
        let p = d.path().join("settings.json");
        std::fs::write(&p, "oops").unwrap();
        let Loaded::Corrupt { backup, .. } = load_from(&p) else { panic!() };
        save_to(&p, &sample()).unwrap();
        assert!(backup.unwrap().exists());
        assert_eq!(load_from(&p), Loaded::Ok(sample()));
    }
}
