//! Which Claude Code sessions are busy right now, from ~/.claude/sessions/<pid>.json (undocumented, so read leniently).
//! The .key files next to them are never opened.
use serde_json::Value;
use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusySession {
    pub session_id: String,
    pub cwd: String,
}

/// A running Claude Code process and what it says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSession {
    pub pid: u32,
    pub session_id: String,
    pub cwd: String,
    pub name: Option<String>,
    /// "cli", "t3-code", ...
    pub entrypoint: Option<String>,
    pub status: String,
    /// When the current status began.
    pub since_ms: i64,
}

/// Every session file whose process is still the one that wrote it.
pub fn live(dir: &Path) -> Vec<LiveSession> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let pid = pid_of(entry.file_name().to_str()?)?;
            let v: Value = serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
            proc_start(&v).filter(|t| process_start(pid) == Some(*t))?;
            let text = |k: &str| v[k].as_str().map(str::to_string);
            let since_ms = ["statusUpdatedAt", "updatedAt", "startedAt"].iter().find_map(|k| v[*k].as_i64()).unwrap_or(0);
            Some(LiveSession {
                pid,
                session_id: text("sessionId").unwrap_or_default(),
                cwd: text("cwd").unwrap_or_default(),
                name: text("name"),
                entrypoint: text("entrypoint"),
                status: text("status")?,
                since_ms,
            })
        })
        .collect()
}

/// `None` when there are session files (or no folder for them) but none reports a status: judge from the logs instead.
/// An empty folder means every session has ended.
pub fn busy(dir: &Path) -> Option<Vec<BusySession>> {
    let (mut any_file, mut any_status) = (false, false);
    let mut busy = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.filter_map(Result::ok) {
        let Some(pid) = entry.file_name().to_str().and_then(pid_of) else { continue };
        any_file = true;
        let Some(v) = std::fs::read(entry.path()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
        let Some(status) = v["status"].as_str() else { continue };
        any_status = true;
        // A crash leaves the file behind and Windows reuses pids, so the start time must match too.
        if status == "busy" && proc_start(&v).is_some_and(|t| process_start(pid) == Some(t)) {
            let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            busy.push(BusySession { session_id: text("sessionId"), cwd: text("cwd") });
        }
    }
    (any_status || !any_file).then_some(busy)
}

fn pid_of(file_name: &str) -> Option<u32> {
    file_name.strip_suffix(".json").filter(|s| s.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()
}

fn proc_start(v: &Value) -> Option<u64> {
    let p = &v["procStart"];
    p.as_u64().or_else(|| p.as_str()?.parse().ok())
}

/// Creation time (FILETIME, UTC) of a process that is still running.
pub(crate) fn process_start(pid: u32) -> Option<u64> {
    const ZERO: FILETIME = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (ZERO, ZERO, ZERO, ZERO);
    let mut code = 0u32;
    // SAFETY: the handle is checked and closed, and every out pointer is a live local.
    let ok = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let ok = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0 && GetExitCodeProcess(process, &mut code) != 0;
        CloseHandle(process);
        ok
    };
    // An ended process can still be opened while something holds a handle to it.
    (ok && code == STILL_ACTIVE as u32).then(|| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::{Command, Stdio};
    use tempfile::TempDir;

    fn write(dir: &TempDir, pid: u32, start: u64, status: &str) {
        let v = serde_json::json!({ "pid": pid, "sessionId": "s1", "cwd": "C:\\work\\App", "status": status, "procStart": start.to_string() });
        fs::write(dir.path().join(format!("{pid}.json")), v.to_string()).unwrap();
    }
    fn me() -> (u32, u64) {
        let pid = std::process::id();
        (pid, process_start(pid).unwrap())
    }

    #[test]
    fn a_running_busy_session_is_reported_and_an_idle_one_is_not() {
        let d = TempDir::new().unwrap();
        let (pid, start) = me();
        write(&d, pid, start, "busy");
        assert_eq!(busy(d.path()), Some(vec![BusySession { session_id: "s1".into(), cwd: "C:\\work\\App".into() }]));
        write(&d, pid, start, "idle");
        assert_eq!(busy(d.path()), Some(vec![]));
    }

    #[test]
    fn a_reused_pid_does_not_count() {
        let d = TempDir::new().unwrap();
        let (pid, start) = me();
        write(&d, pid, start + 1, "busy");
        assert_eq!(busy(d.path()), Some(vec![]));
    }

    #[test]
    fn an_ended_process_does_not_count_even_while_its_handle_is_open() {
        let mut child = Command::new("cmd").args(["/c", "pause"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        let start = process_start(child.id()).expect("running");
        child.kill().unwrap();
        child.wait().unwrap();
        let d = TempDir::new().unwrap();
        write(&d, child.id(), start, "busy");
        assert_eq!(busy(d.path()), Some(vec![]));
    }

    #[test]
    fn unusable_files_mean_unknown() {
        let d = TempDir::new().unwrap();
        assert_eq!(busy(&d.path().join("nope")), None);
        fs::write(d.path().join("12.json"), "{oops").unwrap();
        fs::write(d.path().join("13.json"), r#"{"pid":13}"#).unwrap();
        fs::write(d.path().join("14.key"), r#"{"status":"busy"}"#).unwrap();
        fs::write(d.path().join("notes.json"), r#"{"status":"busy"}"#).unwrap();
        assert_eq!(busy(d.path()), None);
    }

    #[test]
    fn no_open_sessions_means_nobody_is_working() {
        let d = TempDir::new().unwrap();
        assert_eq!(busy(d.path()), Some(vec![]));
    }
}
