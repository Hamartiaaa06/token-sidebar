//! Adds and removes our `statusLine` entry in ~/.claude/settings.json. Touches nothing else in that file.
use crate::limits::STATUSLINE_FLAG;
use crate::model::{Connection, EVENT_USAGE_UPDATED};
use crate::settings::write_json_atomic;
use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

const EXE_NAME: &str = "token-sidebar.exe";
/// Points the app at another settings file. Needed to connect from a debug build.
const PATH_OVERRIDE: &str = "TOKEN_SIDEBAR_CLAUDE_SETTINGS";

pub fn state(_app: &AppHandle) -> Connection {
    match settings_path() {
        Ok(path) => read(&path).state(),
        Err(message) => Connection::Unreadable { message },
    }
}

/// Another status line or an unreadable file is left alone, and the returned state says so.
#[tauri::command]
pub fn connect_usage(app: AppHandle) -> Result<Connection, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Could not find the app's own path: {e}"))?;
    change(&app, |path| connect(path, &command_for(&exe)))
}

#[tauri::command]
pub fn disconnect_usage(app: AppHandle) -> Result<Connection, String> {
    change(&app, disconnect)
}

fn change(app: &AppHandle, edit: impl FnOnce(&Path) -> Result<Connection, String>) -> Result<Connection, String> {
    if cfg!(debug_assertions) && std::env::var_os(PATH_OVERRIDE).is_none() {
        return Err(format!("This is a test build. Set {PATH_OVERRIDE} to use it."));
    }
    let result = edit(&settings_path()?);
    let _ = app.emit(EVENT_USAGE_UPDATED, json!({ "generatedAtMs": chrono::Utc::now().timestamp_millis() }));
    result
}

fn settings_path() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os(PATH_OVERRIDE) {
        return Ok(path.into());
    }
    let home = std::env::var_os("USERPROFILE").ok_or("Your user folder was not found.")?;
    Ok(PathBuf::from(home).join(".claude").join("settings.json"))
}

/// Claude Code runs the command through Git Bash.
fn command_for(exe: &Path) -> String {
    let path = exe.to_string_lossy().replace('\\', "/").replace('$', "\\$").replace('`', "\\`");
    format!("\"{path}\" {STATUSLINE_FLAG}")
}

enum File {
    Missing,
    Settings { root: Map<String, Value>, original: Vec<u8> },
    Unreadable(String),
}

impl File {
    fn state(&self) -> Connection {
        match self {
            File::Missing => Connection::NotConnected,
            File::Unreadable(message) => Connection::Unreadable { message: message.clone() },
            File::Settings { root, .. } => match root.get("statusLine") {
                None | Some(Value::Null) => Connection::NotConnected,
                Some(entry) if is_ours(entry) => Connection::Connected,
                Some(_) => Connection::OtherStatusLine,
            },
        }
    }
}

fn is_ours(entry: &Value) -> bool {
    let command = entry.get("command").and_then(Value::as_str).unwrap_or_default();
    command.to_ascii_lowercase().contains(EXE_NAME) && command.contains(STATUSLINE_FLAG)
}

/// Claude Code may be writing the file at this moment, so trouble counts only when it lasts.
fn read(path: &Path) -> File {
    for _ in 0..5 {
        match read_once(path) {
            File::Unreadable(_) => std::thread::sleep(Duration::from_millis(20)),
            file => return file,
        }
    }
    read_once(path)
}

fn read_once(path: &Path) -> File {
    let original = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return File::Missing,
        Err(_) => return File::Unreadable("Claude Code's settings file could not be opened.".into()),
    };
    match serde_json::from_slice(original.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&original)) {
        Ok(root) => File::Settings { root, original },
        Err(_) => File::Unreadable("Claude Code's settings file is not valid JSON.".into()),
    }
}

fn connect(path: &Path, command: &str) -> Result<Connection, String> {
    until_saved(|| try_connect(path, command))
}

fn disconnect(path: &Path) -> Result<Connection, String> {
    until_saved(|| try_disconnect(path))
}

/// Starts over when the file changed under an edit (`None`).
fn until_saved(edit: impl Fn() -> Result<Option<Connection>, String>) -> Result<Connection, String> {
    for _ in 0..20 {
        if let Some(state) = edit()? {
            return Ok(state);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("Claude Code's settings file keeps changing. Try again in a moment.".into())
}

fn try_connect(path: &Path, command: &str) -> Result<Option<Connection>, String> {
    let file = read(path);
    let state = file.state();
    let (mut root, original) = match file {
        File::Unreadable(_) => return Ok(Some(state)),
        File::Missing => (Map::new(), None),
        File::Settings { root, original } => (root, Some(original)),
    };
    match state {
        Connection::Connected if root["statusLine"]["command"] == command => return Ok(Some(state)),
        Connection::Connected => root["statusLine"]["command"] = command.into(),
        Connection::NotConnected => {
            root.insert("statusLine".into(), json!({ "type": "command", "command": command }));
        }
        Connection::OtherStatusLine | Connection::Unreadable { .. } => return Ok(Some(state)),
    }
    let backup = original.as_ref().map(|bytes| back_up(path, bytes)).transpose()?;
    let saved = replace(path, original.as_deref(), &root);
    if let (Some(backup), Ok(false) | Err(_)) = (backup, &saved) {
        let _ = std::fs::remove_file(backup);
    }
    Ok(saved?.then_some(Connection::Connected))
}

fn try_disconnect(path: &Path) -> Result<Option<Connection>, String> {
    let file = read(path);
    let state = file.state();
    match (file, &state) {
        (File::Settings { mut root, original }, Connection::Connected) => {
            // Plain `remove` would move the last key into the gap.
            root.shift_remove("statusLine");
            Ok(replace(path, Some(&original), &root)?.then_some(Connection::NotConnected))
        }
        _ => Ok(Some(state)),
    }
}

/// Ok(false) when the file is no longer `original`. It is compared last, so another program's edit is not undone.
fn replace(path: &Path, original: Option<&[u8]>, root: &Map<String, Value>) -> Result<bool, String> {
    let staged = path.with_extension("token-sidebar-new");
    write_json_atomic(&staged, root)?;
    let unchanged = match std::fs::read(path) {
        Ok(now) => Some(now.as_slice()) == original,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound && original.is_none(),
    };
    let result = if unchanged { std::fs::rename(&staged, path).map(|()| true) } else { Ok(false) };
    if !matches!(result, Ok(true)) {
        let _ = std::fs::remove_file(&staged);
    }
    result.map_err(|e| format!("Could not save Claude Code's settings: {e}"))
}

/// Never overwrites an earlier backup.
fn back_up(path: &Path, original: &[u8]) -> Result<PathBuf, String> {
    let failed = |e: std::io::Error| format!("Could not back up Claude Code's settings, so nothing was changed: {e}");
    let mut secs = chrono::Utc::now().timestamp();
    loop {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".token-sidebar-backup-{secs}"));
        let backup = path.with_file_name(name);
        match std::fs::File::create_new(&backup) {
            Ok(mut f) => return f.write_all(original).and_then(|()| f.sync_all()).map(|()| backup).map_err(failed),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => secs += 1,
            Err(e) => return Err(failed(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMAND: &str = "\"C:/Program Files/Token Sidebar/token-sidebar.exe\" --statusline";
    const USER_FILE: &str = r#"{
  "zeta": 1,
  "statusLineNote": "keep",
  "env": { "B": "2", "A": "1" },
  "alpha": [1.5, null, "ünïcode"]
}"#;

    fn setup(content: &str) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("settings.json");
        std::fs::write(&path, content).unwrap();
        (d, path)
    }

    fn text(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn compact(json: &str) -> String {
        serde_json::from_str::<Value>(json).unwrap().to_string()
    }

    fn backups(dir: &Path) -> Vec<PathBuf> {
        let is_backup = |p: &PathBuf| p.file_name().unwrap().to_string_lossy().starts_with("settings.json.token-sidebar-backup-");
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(is_backup).collect()
    }

    #[test]
    fn connect_then_disconnect_restores_every_value_in_order() {
        let (d, path) = setup(USER_FILE);
        assert_eq!(read(&path).state(), Connection::NotConnected);
        assert_eq!(connect(&path, COMMAND), Ok(Connection::Connected));
        assert_eq!(read(&path).state(), Connection::Connected);
        let root: Value = serde_json::from_str(&text(&path)).unwrap();
        assert_eq!(root["statusLine"], json!({ "type": "command", "command": COMMAND }));
        assert_eq!(backups(d.path()).iter().map(|p| text(p)).collect::<Vec<_>>(), [USER_FILE]);

        assert_eq!(disconnect(&path), Ok(Connection::NotConnected));
        assert_eq!(compact(&text(&path)), compact(USER_FILE));
    }

    #[test]
    fn disconnect_keeps_the_order_of_keys_added_after_ours() {
        let (_d, path) = setup(&format!(r#"{{"a":1,"statusLine":{{"command":{COMMAND:?}}},"b":2,"c":3}}"#));
        disconnect(&path).unwrap();
        assert_eq!(compact(&text(&path)), r#"{"a":1,"b":2,"c":3}"#);
    }

    #[test]
    fn connecting_twice_changes_nothing_the_second_time() {
        let (d, path) = setup(USER_FILE);
        connect(&path, COMMAND).unwrap();
        let before = text(&path);
        assert_eq!(connect(&path, COMMAND), Ok(Connection::Connected));
        assert_eq!(text(&path), before);
        assert_eq!(backups(d.path()).len(), 1);
    }

    #[test]
    fn a_moved_app_updates_only_the_command() {
        let (d, path) = setup(r#"{"statusLine":{"type":"command","command":"\"D:/Old/Token-Sidebar.exe\" --statusline","padding":0},"b":1}"#);
        assert_eq!(connect(&path, COMMAND), Ok(Connection::Connected));
        let root: Value = serde_json::from_str(&text(&path)).unwrap();
        assert_eq!(root, json!({ "statusLine": { "type": "command", "command": COMMAND, "padding": 0 }, "b": 1 }));
        assert_eq!(backups(d.path()).len(), 1);
    }

    #[test]
    fn missing_file_is_created_without_a_backup() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("settings.json");
        assert_eq!(read(&path).state(), Connection::NotConnected);
        assert_eq!(connect(&path, COMMAND), Ok(Connection::Connected));
        assert_eq!(read(&path).state(), Connection::Connected);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn someone_elses_status_line_is_never_touched() {
        for entry in [r#"{"type":"command","command":"~/mine.sh"}"#, r#""odd""#, "{}", r#"{"command":"token-sidebar.exe"}"#] {
            let content = format!(r#"{{"statusLine":{entry}}}"#);
            let (d, path) = setup(&content);
            assert_eq!(connect(&path, COMMAND), Ok(Connection::OtherStatusLine));
            assert_eq!(disconnect(&path), Ok(Connection::OtherStatusLine));
            assert_eq!(text(&path), content);
            assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn an_invalid_file_is_never_touched() {
        for content in ["{ \"a\": 1,", "[]", ""] {
            let (d, path) = setup(content);
            assert!(matches!(connect(&path, COMMAND), Ok(Connection::Unreadable { .. })));
            assert!(matches!(disconnect(&path), Ok(Connection::Unreadable { .. })));
            assert_eq!(text(&path), content);
            assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_byte_order_mark_is_fine() {
        let (_d, path) = setup("\u{feff}{\"a\":1}");
        assert_eq!(connect(&path, COMMAND), Ok(Connection::Connected));
        assert_eq!(read(&path).state(), Connection::Connected);
    }

    #[test]
    fn two_backups_in_one_second_are_both_kept() {
        let (d, path) = setup("{}");
        back_up(&path, b"one").unwrap();
        back_up(&path, b"two").unwrap();
        assert_eq!(backups(d.path()).len(), 2);
    }

    #[test]
    fn command_is_quoted_for_bash() {
        let exe = Path::new(r"C:\Program Files\Token Sidebar\token-sidebar.exe");
        assert_eq!(command_for(exe), COMMAND);
        assert_eq!(command_for(Path::new(r"C:\a$b\token-sidebar.exe")), r#""C:/a\$b/token-sidebar.exe" --statusline"#);
    }

    #[test]
    fn an_edit_made_while_connecting_is_kept() {
        let (d, path) = setup("{}");
        let edits = std::cell::Cell::new(1);
        let result = until_saved(|| {
            let File::Settings { mut root, original } = read(&path) else { panic!() };
            root.insert("ours".into(), 1.into());
            if edits.replace(0) == 1 {
                std::fs::write(&path, r#"{"theirs":1}"#).unwrap();
            }
            Ok(replace(&path, Some(&original), &root)?.then_some(Connection::Connected))
        });
        assert_eq!(result, Ok(Connection::Connected));
        assert_eq!(compact(&text(&path)), r#"{"theirs":1,"ours":1}"#);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_half_written_file_does_not_show_as_broken() {
        let (_d, path) = setup("{ \"a\": 1,");
        let finish = path.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(15));
            std::fs::write(finish, r#"{"a":1}"#).unwrap();
        });
        assert_eq!(read(&path).state(), Connection::NotConnected);
        writer.join().unwrap();
    }
}
