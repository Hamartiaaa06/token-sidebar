//! The 5 s refresh loop and the snapshot command: joins projects (activity) and limits.
use crate::activity::{self, Seen};
use crate::logs::LogReader;
use crate::model::{ScanInfo, Snapshot, EVENT_USAGE_UPDATED};
use chrono::Local;
use std::os::windows::process::CommandExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

const EVERY: Duration = Duration::from_secs(5);
const PARTIAL_EVERY: Duration = Duration::from_millis(250);

/// What the loop last saw. The commands only read it.
static STATE: LazyLock<Mutex<(Seen, ScanInfo)>> = LazyLock::new(Mutex::default);

fn state() -> MutexGuard<'static, (Seen, ScanInfo)> {
    STATE.lock().unwrap_or_else(|p| p.into_inner())
}

fn observe(reader: &LogReader, sessions_dir: &Path, complete: bool) -> (Seen, ScanInfo) {
    let projects = reader.projects().clone();
    let exists = |folder: &Option<String>| folder.as_ref().is_some_and(|f| Path::new(f).is_dir());
    let folders_found = projects.iter().filter(|(_, p)| exists(&p.folder)).map(|(k, _)| k.clone()).collect();
    let scan = ScanInfo { complete, logs_dir_found: reader.root_found, files: reader.files(), last_error: reader.last_error.clone() };
    (Seen { projects, busy: crate::sessions::busy(sessions_dir), folders_found }, scan)
}

fn claude_dir() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join(".claude")
}

fn emit(app: &AppHandle) {
    let _ = app.emit(EVENT_USAGE_UPDATED, serde_json::json!({ "generatedAtMs": Local::now().timestamp_millis() }));
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let app = app.clone();
    std::thread::Builder::new().name("refresh".into()).spawn(move || {
        let sessions_dir = claude_dir().join("sessions");
        let mut reader = LogReader::new(claude_dir().join("projects"));
        let mut complete = false;
        loop {
            let read = catch_unwind(AssertUnwindSafe(|| {
                let mut published = Instant::now();
                reader.refresh(activity::cutoff_ms(&Local::now()), |r| {
                    if !complete && published.elapsed() >= PARTIAL_EVERY {
                        let partial = observe(r, &sessions_dir, false);
                        *state() = partial;
                        emit(&app);
                        published = Instant::now();
                    }
                });
                let full = observe(&reader, &sessions_dir, true);
                *state() = full;
            }));
            match read {
                Ok(()) => complete = true,
                Err(_) => state().1.last_error = Some("Could not read the Claude Code logs. Trying again.".into()),
            }
            // Apart from the logs, so a problem there never silences the limit alert.
            let _ = catch_unwind(AssertUnwindSafe(|| {
                crate::alerts::check(&app, &crate::limits::current(&app, Local::now().timestamp_millis()));
            }));
            emit(&app);
            std::thread::sleep(EVERY);
        }
    })?;
    Ok(())
}

/// The title Claude Code's logs give a session.
pub fn session_title(session_id: &str) -> Option<String> {
    state().0.projects.values().find_map(|p| p.sessions.get(session_id)?.title().map(str::to_string))
}

#[tauri::command]
pub fn get_snapshot(app: AppHandle) -> Result<Snapshot, String> {
    let now = Local::now();
    let generated_at_ms = now.timestamp_millis();
    let limits = crate::limits::current(&app, generated_at_ms);
    let state = state();
    let (projects, days) = activity::build(&state.0, &now);
    Ok(Snapshot { generated_at_ms, limits, projects, days, scan: state.1.clone() })
}

#[tauri::command]
pub fn open_project(project_key: String) -> Result<(), String> {
    let folder = folder_to_open(&state().0, &project_key)?;
    // Explorer splits an unquoted path at commas, and Command only quotes for spaces.
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("\"{folder}\""))
        .spawn()
        .map(drop)
        .map_err(|e| format!("Could not open File Explorer: {e}"))
}

/// The project's folder from our own state, checked to exist. The UI never supplies a path.
fn folder_to_open(seen: &Seen, project_key: &str) -> Result<String, String> {
    let folder = seen.projects.get(project_key).and_then(|p| p.folder.as_ref()).ok_or("This project's folder is not known.")?;
    // Explorer does not understand forward slashes.
    let folder = folder.replace('/', "\\");
    let path = Path::new(&folder);
    if path.is_absolute() && path.is_dir() {
        Ok(folder)
    } else {
        Err(format!("This folder no longer exists: {folder}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logs::ProjectLog;

    #[test]
    fn only_known_existing_folders_open() {
        let d = tempfile::tempdir().unwrap();
        let real = d.path().to_str().unwrap().to_string();
        let project = |folder: Option<String>| ProjectLog { folder, ..Default::default() };
        let seen = Seen {
            projects: [
                ("ok".to_string(), project(Some(real.replace('\\', "/")))),
                ("gone".to_string(), project(Some(format!("{real}\\gone")))),
                ("relative".to_string(), project(Some(".".into()))),
                ("unknown".to_string(), project(None)),
            ]
            .into(),
            ..Default::default()
        };
        assert_eq!(folder_to_open(&seen, "ok"), Ok(real.clone()));
        assert!(folder_to_open(&seen, "gone").unwrap_err().contains("no longer exists"));
        assert!(folder_to_open(&seen, "relative").is_err());
        assert!(folder_to_open(&seen, "unknown").is_err());
        assert!(folder_to_open(&seen, &real).is_err());
    }

    fn memory_mb(field: &str) -> String {
        let ps = format!("[math]::Round((Get-Process -Id {}).{field}/1MB,1)", std::process::id());
        let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ps]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Reads the real logs; prints only counts, times and checks.
    /// CHECK_AT_MS fixes "now" and ignores later lines, so another reader can be compared with it.
    /// Run: cargo test --release real_logs -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_logs() {
        use chrono::TimeZone;
        let now = std::env::var("CHECK_AT_MS").ok().map_or_else(Local::now, |v| Local.timestamp_millis_opt(v.parse().unwrap()).unwrap());
        let now_ms = now.timestamp_millis();
        let before = memory_mb("PrivateMemorySize64");
        let mut reader = LogReader::new(claude_dir().join("projects"));
        let mut partials = 0;
        let t = Instant::now();
        reader.refresh(activity::cutoff_ms(&now), |_| partials += 1);
        let first = t.elapsed();
        let t = Instant::now();
        reader.refresh(activity::cutoff_ms(&now), |_| {});
        let (mut seen, scan) = observe(&reader, &claude_dir().join("sessions"), true);
        let idle = t.elapsed();
        println!("first scan {first:?}, idle refresh with publish {idle:?}, progress calls {partials}, files {}, error {}", scan.files, scan.last_error.is_some());
        println!("private MB: before {before}, after {}; peak working set {}", memory_mb("PrivateMemorySize64"), memory_mb("PeakWorkingSet64"));

        let keys: Vec<String> = seen.projects.keys().cloned().collect();
        for p in seen.projects.values_mut() {
            p.weights.retain(|w| w.0 <= now_ms);
            p.sessions.values_mut().for_each(|s| s.stamps.retain(|t| *t <= now_ms));
        }
        let t = Instant::now();
        let (projects, days) = activity::build(&seen, &now);
        println!("build {:?}, session files usable {}", t.elapsed(), seen.busy.is_some());
        for p in &projects {
            let i = keys.iter().position(|k| *k == p.project_key).unwrap();
            println!(
                "RESULT {{\"i\":{i},\"color\":{},\"last\":{},\"title\":{},\"today\":[{},{},{}],\"week\":[{},{},{}]}} working={} folder={}",
                p.color_index, p.last_active_ms, p.latest_title.is_some(), p.today.active_ms, p.today.sessions, p.today.share,
                p.last7_days.active_ms, p.last7_days.sessions, p.last7_days.share, p.working, p.folder_found
            );
        }
        println!("DAYS {:?}", days.iter().map(|d| d.active_ms).collect::<Vec<_>>());
        let sum = |f: fn(&crate::model::Project) -> f64| projects.iter().map(f).sum::<f64>();
        for share in [sum(|p| p.today.share), sum(|p| p.last7_days.share)] {
            assert!(share == 0.0 || (share - 1.0).abs() < 1e-9);
        }
        assert_eq!(days.len(), 7);
        assert_eq!(days.iter().map(|d| d.active_ms).sum::<i64>(), projects.iter().map(|p| p.last7_days.active_ms).sum::<i64>());
        assert_eq!(days[6].active_ms, projects.iter().map(|p| p.today.active_ms).sum::<i64>());
        assert!(projects.iter().all(|p| p.last_active_ms <= now_ms));
    }
}
