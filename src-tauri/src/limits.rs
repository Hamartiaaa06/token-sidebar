//! Usage limits of Claude, Gemini and GPT Astra, read from T3 Code's provider caches (`~/.t3/caches`).
//! For Claude there is a second source: the app doubles as Claude Code's status line command
//! (`token-sidebar.exe --statusline`), so every session writes its own report file and the sidebar reads them all.
use crate::model::{Connection, LimitWindow, Limits, ProviderId, ProviderLimits};
use crate::settings::write_json_atomic;
use chrono::{DateTime, FixedOffset, Local, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::AppHandle;

pub const STATUSLINE_FLAG: &str = "--statusline";

const APP_ID: &str = "dev.tokensidebar.app";
const KEEP_REPORTS: Duration = Duration::from_secs(8 * 24 * 60 * 60);
/// A capture time further ahead than this means the PC clock was moved back. It would otherwise win for days.
const CLOCK_SLACK_MS: i64 = 60_000;
/// Reported reset times move a little within one limit window.
pub const SAME_WINDOW_MS: i64 = 30 * 60 * 1000;
const KEEP_EARLIER: usize = 500;

/// One limit as a session last saw it change.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reading {
    used_percent: f64,
    resets_at_ms: i64,
    captured_at_ms: i64,
    /// The session's total API time at capture. It only grows when Claude replies.
    api_duration_ms: Option<f64>,
    /// We saw the API time grow, so these numbers came with a reply. A session's first report may repeat old ones.
    #[serde(default)]
    confirmed: bool,
}

/// A session's report file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    five_hour: Option<Reading>,
    seven_day: Option<Reading>,
    /// API times of earlier readings. A session open in two terminals has two API times, and the idle one repeats its last.
    #[serde(default)]
    earlier_api_ms: Vec<f64>,
}

struct Input {
    session: Option<String>,
    report: Report,
}

/// The status line command: JSON on stdin, one text line on stdout. Runs without starting the app.
pub fn run_statusline() {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut raw = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut raw);
    let line = statusline(usage_dir().as_deref(), &raw, now_ms);
    let _ = writeln!(std::io::stdout(), "{line}");
}

pub fn current(app: &AppHandle, now_ms: i64) -> Limits {
    let connection = crate::connection::state(app);
    let dir = usage_dir();
    if let Some(dir) = &dir {
        delete_old_reports(dir);
    }
    let reports = match (&connection, &dir) {
        (Connection::Connected, Some(dir)) => load_reports(dir, now_ms),
        _ => vec![],
    };
    let status_line = [pick(&reports, |r| r.five_hour, now_ms), pick(&reports, |r| r.seven_day, now_ms)];
    Limits { connection, providers: providers(t3_caches_dir().as_deref(), status_line, now_ms) }
}

fn t3_caches_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(|v| PathBuf::from(v).join(".t3").join("caches"))
}

/// Where T3 Code keeps one of a provider's two windows. `kind` is the fallback when the id is not found.
struct Wanted {
    id: &'static str,
    kind: Option<&'static str>,
}

struct Source {
    provider: ProviderId,
    name: &'static str,
    file: &'static str,
    five_hour: Wanted,
    seven_day: Wanted,
}

const SOURCES: [Source; 3] = [
    Source {
        provider: ProviderId::Claude,
        name: "Claude",
        file: "claudeAgent.json",
        five_hour: Wanted { id: "five_hour", kind: Some("session") },
        seven_day: Wanted { id: "seven_day", kind: Some("weekly") },
    },
    // Antigravity also reports "3p-*" windows of the same kinds, for other models. So Gemini goes by id only.
    Source {
        provider: ProviderId::Gemini,
        name: "Gemini",
        file: "antigravity.json",
        five_hour: Wanted { id: "gemini-5h", kind: None },
        seven_day: Wanted { id: "gemini-weekly", kind: None },
    },
    Source {
        provider: ProviderId::Codex,
        name: "GPT Astra",
        file: "codex.json",
        five_hour: Wanted { id: "primary", kind: Some("session") },
        seven_day: Wanted { id: "secondary", kind: Some("weekly") },
    },
];

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3Usage {
    checked_at: DateTime<FixedOffset>,
    windows: Vec<Value>,
}

/// Each window from the source that captured it last. `status_line` is Claude's 5-hour and weekly window.
fn providers(t3_dir: Option<&Path>, status_line: [LimitWindow; 2], now_ms: i64) -> Vec<ProviderLimits> {
    SOURCES
        .iter()
        .map(|source| {
            let usage = t3_dir.and_then(|d| read_t3(&d.join(source.file), now_ms));
            let window = |wanted| usage.as_ref().map_or(LimitWindow::Unknown, |u| t3_window(u, wanted, now_ms));
            let (mut five_hour, mut seven_day) = (window(&source.five_hour), window(&source.seven_day));
            if source.provider == ProviderId::Claude {
                five_hour = fresher(five_hour, status_line[0]);
                seven_day = fresher(seven_day, status_line[1]);
            }
            ProviderLimits { id: source.provider, name: source.name.into(), five_hour, seven_day }
        })
        .collect()
}

// A writer may truncate the file before replacing its contents. Keep the original
// capture and reset times across a few polls, but clear on explicit sign-out.
fn read_t3(path: &Path, now_ms: i64) -> Option<T3Usage> {
    use std::{collections::BTreeMap, sync::Mutex};
    static LAST: Mutex<BTreeMap<PathBuf, (i64, T3Usage)>> = Mutex::new(BTreeMap::new());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());

    let bytes = std::fs::read(path).ok();
    let Some(mut json) = bytes.and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
        return last.get(path).filter(|(at, _)| at.abs_diff(now_ms) <= 20_000).map(|(_, usage)| usage.clone());
    };
    last.remove(path);
    let usage: T3Usage = serde_json::from_value(json.get_mut("usageLimits")?.take()).ok()?;
    if usage.checked_at.timestamp_millis() > now_ms + CLOCK_SLACK_MS {
        return None;
    }
    last.insert(path.to_owned(), (now_ms, usage.clone()));
    Some(usage)
}

fn t3_window(usage: &T3Usage, wanted: &Wanted, now_ms: i64) -> LimitWindow {
    let by = |key: &str, value: &str| usage.windows.iter().find(|w| w.get(key).and_then(Value::as_str) == Some(value));
    let Some(window) = by("id", wanted.id).or_else(|| by("kind", wanted.kind?)) else { return LimitWindow::Unknown };
    let Some(used_percent) = window.get("usedPercent").and_then(Value::as_f64).filter(|p| *p >= 0.0) else { return LimitWindow::Unknown };
    let captured_at_ms = usage.checked_at.timestamp_millis();
    let used_percent = used_percent.min(100.0);
    let reported = match window.get("resetsAt") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let Some(t) = value.as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()) else { return LimitWindow::Unknown };
            Some(t)
        }
    };
    // An unused window may have no reset time yet. It can end no later than one full length after the check.
    let full_length = || window.get("windowDurationMins").and_then(Value::as_i64).filter(|m| (1..=10080).contains(m)).map(|m| captured_at_ms + m * 60_000);
    match reported.map(|t| t.timestamp_millis()).or_else(full_length) {
        None => LimitWindow::Unknown,
        Some(resets_at_ms) if resets_at_ms > now_ms => LimitWindow::Known { used_percent, resets_at_ms, captured_at_ms },
        Some(reset_at_ms) => LimitWindow::Reset { reset_at_ms, captured_at_ms },
    }
}

/// The window captured last. T3 Code's wins a tie, and any reading beats none.
fn fresher(t3: LimitWindow, status_line: LimitWindow) -> LimitWindow {
    let captured = |w: LimitWindow| match w {
        LimitWindow::Unknown => None,
        LimitWindow::Known { captured_at_ms, .. } | LimitWindow::Reset { captured_at_ms, .. } => Some(captured_at_ms),
    };
    if captured(status_line) > captured(t3) { status_line } else { t3 }
}

/// Percentages are rounded down. The tolerance keeps 0.29 * 100 = 28.999999999999996 at 29.
pub fn whole_percent(used_percent: f64) -> i64 {
    (used_percent + 1e-6).floor().clamp(0.0, 100.0) as i64
}

/// Local time such as "3:45 PM".
pub fn clock_time(ms: i64) -> String {
    Local.timestamp_millis_opt(ms).single().map(|t| t.format("%-I:%M %p").to_string()).unwrap_or_default()
}

/// The same folder as Tauri's app config dir, found without starting Tauri. The app and the command both use this one.
fn usage_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(|v| PathBuf::from(v).join(APP_ID).join("usage"))
}

fn statusline(dir: Option<&Path>, raw: &[u8], now_ms: i64) -> String {
    let input = parse_input(raw, now_ms);
    let mut reports = vec![];
    if let Some(dir) = dir {
        if let Some(session) = &input.session {
            let before = read_report(&dir.join(format!("{session}.json")), now_ms).unwrap_or_default();
            let after = merge(&before, &input.report, now_ms);
            if after != before {
                let _ = save_report(dir, session, &after);
            }
        }
        reports = load_reports(dir, now_ms);
    }
    let show = |window: fn(&Report) -> Option<Reading>| match pick(&reports, window, now_ms) {
        LimitWindow::Unknown => pick(std::slice::from_ref(&input.report), window, now_ms),
        found => found,
    };
    status_text(show(|r| r.five_hour), show(|r| r.seven_day))
}

/// Anything missing or odd is simply left out.
fn parse_input(raw: &[u8], now_ms: i64) -> Input {
    let text = String::from_utf8_lossy(raw);
    let json: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or(Value::Null);
    let api_duration_ms = json.pointer("/cost/total_api_duration_ms").and_then(Value::as_f64);
    let reading = |name: &str| {
        let window = json.pointer(&format!("/rate_limits/{name}"))?;
        let used_percent = window.get("used_percentage")?.as_f64().filter(|p| *p >= 0.0)?;
        let resets_at = window.get("resets_at")?.as_f64().filter(|s| *s > 0.0 && *s < 1e11)?;
        Some(Reading { used_percent, resets_at_ms: (resets_at * 1000.0) as i64, captured_at_ms: now_ms, api_duration_ms, confirmed: false })
    };
    Input {
        session: json.get("session_id").and_then(Value::as_str).and_then(file_stem),
        report: Report { five_hour: reading("five_hour"), seven_day: reading("seven_day"), ..Default::default() },
    }
}

fn file_stem(session_id: &str) -> Option<String> {
    let stem: String = session_id.chars().take(100).map(|c| if is_stem_char(c) { c } else { '_' }).collect();
    (!stem.is_empty()).then_some(stem)
}

fn is_stem_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

fn merge(before: &Report, input: &Report, now_ms: i64) -> Report {
    let earlier = &before.earlier_api_ms;
    let mut after = Report {
        five_hour: merge_window(before.five_hour, input.five_hour, earlier, now_ms),
        seven_day: merge_window(before.seven_day, input.seven_day, earlier, now_ms),
        earlier_api_ms: earlier.clone(),
    };
    for (old, new) in [(before.five_hour, after.five_hour), (before.seven_day, after.seven_day)] {
        let replaced = old.and_then(|o| o.api_duration_ms).filter(|ms| new.is_some_and(|n| n.api_duration_ms != Some(*ms)));
        after.earlier_api_ms.extend(replaced.filter(|ms| !after.earlier_api_ms.contains(ms)));
    }
    let extra = after.earlier_api_ms.len().saturating_sub(KEEP_EARLIER);
    after.earlier_api_ms.drain(..extra);
    after
}

/// Claude Code also runs the command when nothing new arrived, and then repeats old percentages.
/// Only a reading that came with a new reply replaces the stored one.
fn merge_window(before: Option<Reading>, input: Option<Reading>, earlier_api_ms: &[f64], now_ms: i64) -> Option<Reading> {
    let Some(new) = input.filter(|n| n.resets_at_ms > now_ms) else { return before };
    // No API time yet: these numbers were carried over from an earlier conversation.
    if new.api_duration_ms == Some(0.0) {
        return before;
    }
    let Some(old) = before else { return Some(new) };
    // A later run of the same session may have finished first.
    if old.captured_at_ms > now_ms {
        return before;
    }
    let confirmed = match (new.api_duration_ms, old.api_duration_ms) {
        (Some(ms), _) if earlier_api_ms.contains(&ms) => return before,
        (Some(ms), Some(old_ms)) => ms > old_ms,
        _ => (new.used_percent, new.resets_at_ms) != (old.used_percent, old.resets_at_ms),
    };
    // Less API time than before: another terminal of this session, seen for the first time.
    let first_seen = new.api_duration_ms.is_some() && new.api_duration_ms < old.api_duration_ms && is_ahead(&new, &old);
    if confirmed || first_seen { Some(Reading { confirmed, ..new }) } else { before }
}

/// Usage only grows within a limit window, so an unconfirmed reading that is lower must be an old one.
fn is_ahead(new: &Reading, than: &Reading) -> bool {
    let later = new.resets_at_ms - than.resets_at_ms;
    later > SAME_WINDOW_MS || (later.abs() <= SAME_WINDOW_MS && new.used_percent >= than.used_percent)
}

/// The newest confirmed capture wins, whichever session it came from, unless a later first report is ahead of it.
fn pick(reports: &[Report], window: impl Fn(&Report) -> Option<Reading>, now_ms: i64) -> LimitWindow {
    let mut readings: Vec<Reading> = reports.iter().filter_map(window).collect();
    readings.sort_by_key(|r| r.captured_at_ms);
    let best = readings.into_iter().reduce(|best, r| if r.confirmed || is_ahead(&r, &best) { r } else { best });
    match best {
        None => LimitWindow::Unknown,
        Some(r) if r.resets_at_ms > now_ms => {
            LimitWindow::Known { used_percent: r.used_percent, resets_at_ms: r.resets_at_ms, captured_at_ms: r.captured_at_ms }
        }
        Some(r) => LimitWindow::Reset { reset_at_ms: r.resets_at_ms, captured_at_ms: r.captured_at_ms },
    }
}

fn status_text(five_hour: LimitWindow, seven_day: LimitWindow) -> String {
    let mut parts = vec![];
    match five_hour {
        LimitWindow::Known { used_percent, resets_at_ms, .. } => {
            parts.push(format!("5h {}% (resets {})", whole_percent(used_percent), clock_time(resets_at_ms)))
        }
        LimitWindow::Reset { .. } => parts.push("5h limit has reset".into()),
        LimitWindow::Unknown => {}
    }
    match seven_day {
        LimitWindow::Known { used_percent, .. } => parts.push(format!("week {}%", whole_percent(used_percent))),
        LimitWindow::Reset { .. } => parts.push("weekly limit has reset".into()),
        LimitWindow::Unknown => {}
    }
    if parts.is_empty() { "Claude usage: waiting for first reply".into() } else { parts.join(" · ") }
}

fn files(dir: &Path, wanted: fn(&str) -> bool) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(move |p| p.file_name().and_then(|n| n.to_str()).is_some_and(wanted))
}

fn is_report(name: &str) -> bool {
    name.strip_suffix(".json").is_some_and(|stem| stem.chars().all(is_stem_char))
}

/// `<session>.<process id>.json`, and the temp file it is written through. A cancelled run leaves them behind.
fn is_staging(name: &str) -> bool {
    let stem = name.strip_suffix(".tmp").unwrap_or(name).strip_suffix(".json").and_then(|s| s.rsplit_once('.'));
    stem.is_some_and(|(session, pid)| session.chars().all(is_stem_char) && pid.parse::<u32>().is_ok())
}

fn load_reports(dir: &Path, now_ms: i64) -> Vec<Report> {
    files(dir, is_report).filter_map(|p| read_report(&p, now_ms)).collect()
}

fn read_report(path: &Path, now_ms: i64) -> Option<Report> {
    let report: Report = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let plausible = |r: &Reading| r.captured_at_ms <= now_ms + CLOCK_SLACK_MS;
    Some(Report { five_hour: report.five_hour.filter(plausible), seven_day: report.seven_day.filter(plausible), ..report })
}

/// Staged under a name with our process id, because two runs of the same session can overlap.
fn save_report(dir: &Path, session: &str, report: &Report) -> Result<(), String> {
    let staged = dir.join(format!("{session}.{}.json", std::process::id()));
    write_json_atomic(&staged, report)?;
    let target = dir.join(format!("{session}.json"));
    let mut result = std::fs::rename(&staged, &target);
    // Windows can refuse for a moment while another process replaces the same file.
    for _ in 0..5 {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        result = std::fs::rename(&staged, &target);
    }
    result.map_err(|e| {
        let _ = std::fs::remove_file(&staged);
        e.to_string()
    })
}

fn delete_old_reports(dir: &Path) {
    for path in files(dir, |name| is_report(name) || is_staging(name)) {
        let age = path.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > KEEP_REPORTS) {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_797_843_600_000;
    const MIN: i64 = 60_000;
    const WAITING: &str = "Claude usage: waiting for first reply";

    fn window(used: f64, resets_in_min: i64) -> Value {
        json!({ "used_percentage": used, "resets_at": (NOW + resets_in_min * MIN) / 1000 })
    }

    fn input(session: &str, api_ms: i64, five: Value, week: Value) -> Vec<u8> {
        let mut limits = json!({});
        for (name, w) in [("five_hour", five), ("seven_day", week)] {
            if !w.is_null() {
                limits[name] = w;
            }
        }
        json!({ "session_id": session, "cwd": "C:/secret", "transcript_path": "C:/secret.jsonl",
                "cost": { "total_api_duration_ms": api_ms }, "rate_limits": limits })
        .to_string()
        .into_bytes()
    }

    fn five_hour(dir: &Path, now_ms: i64) -> LimitWindow {
        pick(&load_reports(dir, now_ms), |r| r.five_hour, now_ms)
    }

    fn week(dir: &Path, now_ms: i64) -> LimitWindow {
        pick(&load_reports(dir, now_ms), |r| r.seven_day, now_ms)
    }

    fn known(used_percent: f64, resets_in_min: i64, captured_at_ms: i64) -> LimitWindow {
        LimitWindow::Known { used_percent, resets_at_ms: NOW + resets_in_min * MIN, captured_at_ms }
    }

    #[test]
    fn first_reply_is_stored_and_printed() {
        let d = tempfile::tempdir().unwrap();
        let line = statusline(Some(d.path()), &input("s1", 10, window(23.9, 60), window(41.2, 3000)), NOW);
        assert_eq!(line, format!("5h 23% (resets {}) · week 41%", clock_time(NOW + 60 * MIN)));
        assert_eq!(five_hour(d.path(), NOW), known(23.9, 60, NOW));
        assert_eq!(week(d.path(), NOW), known(41.2, 3000, NOW));
        let stored = std::fs::read_to_string(d.path().join("s1.json")).unwrap();
        assert!(!stored.contains("secret"));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn odd_input_never_fails() {
        let d = tempfile::tempdir().unwrap();
        for raw in [
            &b""[..],
            b"garbage",
            b"\xff\xfe\x00",
            b"[]",
            b"null",
            br#"{"session_id":5,"rate_limits":"x"}"#,
            br#"{"session_id":"a","rate_limits":{"five_hour":{"used_percentage":"9","resets_at":null},"seven_day":7}}"#,
            br#"{"session_id":"a","rate_limits":{"five_hour":{"used_percentage":-1,"resets_at":1e300}}}"#,
        ] {
            assert_eq!(statusline(Some(d.path()), raw, NOW), WAITING);
        }
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
    }

    #[test]
    fn numbers_are_printed_even_when_nothing_can_be_stored() {
        let line = statusline(None, &input("s", 1, window(5.0, 60), Value::Null), NOW);
        assert_eq!(line, format!("5h 5% (resets {})", clock_time(NOW + 60 * MIN)));
    }

    #[test]
    fn each_window_can_be_absent() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(statusline(Some(d.path()), &input("s", 1, Value::Null, window(41.0, 3000)), NOW), "week 41%");
        assert_eq!(five_hour(d.path(), NOW), LimitWindow::Unknown);
    }

    #[test]
    fn idle_session_repeating_old_numbers_does_not_win() {
        let d = tempfile::tempdir().unwrap();
        let old = input("idle", 10, window(20.0, 60), Value::Null);
        statusline(Some(d.path()), &old, NOW);
        statusline(Some(d.path()), &input("busy", 99, window(50.0, 60), Value::Null), NOW + MIN);
        let line = statusline(Some(d.path()), &old, NOW + 2 * MIN);
        assert!(line.starts_with("5h 50%"), "{line}");
        assert_eq!(five_hour(d.path(), NOW + 2 * MIN), known(50.0, 60, NOW + MIN));
    }

    #[test]
    fn a_new_reply_with_the_same_percentage_is_fresh() {
        let d = tempfile::tempdir().unwrap();
        statusline(Some(d.path()), &input("s", 10, window(20.0, 60), Value::Null), NOW);
        statusline(Some(d.path()), &input("s", 11, window(20.0, 60), Value::Null), NOW + MIN);
        assert_eq!(five_hour(d.path(), NOW + MIN), known(20.0, 60, NOW + MIN));
    }

    #[test]
    fn without_api_time_changed_values_count_as_fresh() {
        let d = tempfile::tempdir().unwrap();
        let raw = |used: f64| json!({ "session_id": "s", "rate_limits": { "five_hour": window(used, 60) } }).to_string().into_bytes();
        statusline(Some(d.path()), &raw(20.0), NOW);
        statusline(Some(d.path()), &raw(20.0), NOW + MIN);
        assert_eq!(five_hour(d.path(), NOW + MIN), known(20.0, 60, NOW));
        statusline(Some(d.path()), &raw(21.0), NOW + 2 * MIN);
        assert_eq!(five_hour(d.path(), NOW + 2 * MIN), known(21.0, 60, NOW + 2 * MIN));
    }

    #[test]
    fn numbers_carried_into_a_new_conversation_are_not_stored() {
        let d = tempfile::tempdir().unwrap();
        let line = statusline(Some(d.path()), &input("cleared", 0, window(20.0, 60), Value::Null), NOW);
        assert!(line.starts_with("5h 20%"), "{line}");
        assert_eq!(five_hour(d.path(), NOW), LimitWindow::Unknown);
    }

    #[test]
    fn missing_window_keeps_its_value_and_capture_time() {
        let d = tempfile::tempdir().unwrap();
        statusline(Some(d.path()), &input("s", 10, window(20.0, 60), window(40.0, 3000)), NOW);
        statusline(Some(d.path()), &input("s", 11, window(22.0, 60), Value::Null), NOW + MIN);
        assert_eq!(five_hour(d.path(), NOW + MIN), known(22.0, 60, NOW + MIN));
        assert_eq!(week(d.path(), NOW + MIN), known(40.0, 3000, NOW));
    }

    #[test]
    fn a_finished_window_shows_as_reset() {
        let d = tempfile::tempdir().unwrap();
        statusline(Some(d.path()), &input("s", 10, window(90.0, 60), window(40.0, 3000)), NOW);
        let later = NOW + 61 * MIN;
        assert_eq!(five_hour(d.path(), later), LimitWindow::Reset { reset_at_ms: NOW + 60 * MIN, captured_at_ms: NOW });
        assert_eq!(statusline(Some(d.path()), b"", later), "5h limit has reset · week 40%");
    }

    #[test]
    fn a_report_that_already_ended_is_not_stored() {
        let d = tempfile::tempdir().unwrap();
        statusline(Some(d.path()), &input("s", 10, window(90.0, -1), Value::Null), NOW);
        assert_eq!(five_hour(d.path(), NOW), LimitWindow::Unknown);
    }

    #[test]
    fn an_overtaken_run_does_not_replace_a_later_one() {
        let d = tempfile::tempdir().unwrap();
        statusline(Some(d.path()), &input("s", 20, window(30.0, 60), Value::Null), NOW + 50);
        statusline(Some(d.path()), &input("s", 10, window(20.0, 60), Value::Null), NOW);
        assert_eq!(five_hour(d.path(), NOW + 50), known(30.0, 60, NOW + 50));
    }

    #[test]
    fn a_capture_from_the_future_is_ignored() {
        let d = tempfile::tempdir().unwrap();
        statusline(Some(d.path()), &input("s", 10, window(90.0, 6000), Value::Null), NOW + 1000 * MIN);
        assert_eq!(five_hour(d.path(), NOW), LimitWindow::Unknown);
        statusline(Some(d.path()), &input("s", 11, window(10.0, 60), Value::Null), NOW);
        assert_eq!(five_hour(d.path(), NOW), known(10.0, 60, NOW));
    }

    #[test]
    fn hostile_session_id_stays_in_the_folder() {
        let d = tempfile::tempdir().unwrap();
        let usage = d.path().join("usage");
        statusline(Some(&usage), &input("../../a:b\\c", 1, window(5.0, 60), Value::Null), NOW);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
        assert!(matches!(five_hour(&usage, NOW), LimitWindow::Known { .. }));
    }

    #[test]
    fn unreadable_reports_are_skipped() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("bad.json"), "{ nope").unwrap();
        statusline(Some(d.path()), &input("s", 1, window(5.0, 60), Value::Null), NOW);
        assert_eq!(five_hour(d.path(), NOW), known(5.0, 60, NOW));
    }

    #[test]
    fn only_our_old_reports_are_deleted() {
        let d = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(9 * 24 * 60 * 60);
        for name in ["old.json", "new.json", "my notes.json", "old.txt"] {
            let f = std::fs::File::create(d.path().join(name)).unwrap();
            if name != "new.json" {
                f.set_modified(old).unwrap();
            }
        }
        delete_old_reports(d.path());
        let mut left: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["my notes.json", "new.json", "old.txt"]);
    }

    #[test]
    fn percentages_round_down() {
        assert_eq!([79.99, 0.29 * 100.0, 0.4, 100.0].map(whole_percent), [79, 29, 0, 100]);
    }

    #[test]
    fn folder_uses_the_app_identifier() {
        let conf: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], APP_ID);
    }

    /// T3 Code's cache file, cut down to what is read plus some of what is ignored.
    fn t3_file(dir: &Path, name: &str, checked_at_ms: i64, windows: Value) {
        let usage = json!({ "checkedAt": rfc3339(checked_at_ms), "windows": windows, "resetCredits": { "availableCount": 0 } });
        std::fs::write(dir.join(name), json!({ "displayName": "x", "usageLimits": usage }).to_string()).unwrap();
    }

    fn rfc3339(ms: i64) -> String {
        DateTime::from_timestamp_millis(ms).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    fn t3(id: &str, kind: &str, used: f64, resets_in_min: i64) -> Value {
        json!({ "id": id, "kind": kind, "label": "x", "usedPercent": used, "resetsAt": rfc3339(NOW + resets_in_min * MIN), "windowDurationMins": 300 })
    }

    const NOTHING: [LimitWindow; 2] = [LimitWindow::Unknown, LimitWindow::Unknown];

    fn windows(p: &ProviderLimits) -> [LimitWindow; 2] {
        [p.five_hour, p.seven_day]
    }

    #[test]
    fn partial_write_preserves_capture_but_does_not_extend_reset_or_grace() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("codex.json");
        t3_file(d.path(), "codex.json", NOW, json!([t3("primary", "session", 125.0, 1)]));
        let read = |ms| providers(Some(d.path()), NOTHING, NOW + ms)[2].five_hour;
        assert_eq!(read(50000), known(100.0, 1, NOW));
        std::fs::write(&path, "{").unwrap();
        assert_eq!(read(55000), known(100.0, 1, NOW));
        assert!(matches!(read(60000), LimitWindow::Reset { .. }));
        assert_eq!(read(75000), LimitWindow::Unknown);
        t3_file(d.path(), "codex.json", NOW, json!([t3("primary", "session", 3.0, 90)]));
        assert_eq!(read(80000), known(3.0, 90, NOW));
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(read(85000), LimitWindow::Unknown);
    }

    #[test]
    fn bad_dates_and_negative_usage_do_not_create_alerts() {
        let d = tempfile::tempdir().unwrap();
        t3_file(d.path(), "codex.json", NOW, json!([
            {"id":"primary", "usedPercent":95, "resetsAt":"bad", "windowDurationMins":300},
            t3("secondary", "weekly", -1.0, 80)
        ]));
        assert_eq!(windows(&providers(Some(d.path()), NOTHING, NOW)[2]), NOTHING);
    }

    #[test]
    fn all_three_t3_caches_are_read() {
        let d = tempfile::tempdir().unwrap();
        t3_file(d.path(), "claudeAgent.json", NOW - MIN, json!([t3("five_hour", "session", 6.0, 60), t3("seven_day", "weekly", 24.0, 3000)]));
        // The other models' windows come first, so picking by kind would take them.
        t3_file(d.path(), "antigravity.json", NOW - 2 * MIN, json!([
            t3("3p-5h", "session", 91.0, 10), t3("3p-weekly", "weekly", 92.0, 20),
            t3("gemini-5h", "session", 3.5, 200), t3("gemini-weekly", "weekly", 3.4, 9000),
        ]));
        t3_file(d.path(), "codex.json", NOW - 3 * MIN, json!([t3("primary", "session", 8.0, 80), t3("secondary", "weekly", 1.0, 8000)]));
        let all = providers(Some(d.path()), NOTHING, NOW);
        assert_eq!(all.iter().map(|p| (p.id, p.name.as_str())).collect::<Vec<_>>(), [(ProviderId::Claude, "Claude"), (ProviderId::Gemini, "Gemini"), (ProviderId::Codex, "GPT Astra")]);
        assert_eq!(windows(&all[0]), [known(6.0, 60, NOW - MIN), known(24.0, 3000, NOW - MIN)]);
        assert_eq!(windows(&all[1]), [known(3.5, 200, NOW - 2 * MIN), known(3.4, 9000, NOW - 2 * MIN)]);
        assert_eq!(windows(&all[2]), [known(8.0, 80, NOW - 3 * MIN), known(1.0, 8000, NOW - 3 * MIN)]);
    }

    #[test]
    fn claude_and_astra_fall_back_to_the_window_kind_but_gemini_does_not() {
        let d = tempfile::tempdir().unwrap();
        let renamed = json!([t3("a", "session", 6.0, 60), t3("b", "weekly", 24.0, 3000)]);
        for file in ["claudeAgent.json", "antigravity.json", "codex.json"] {
            t3_file(d.path(), file, NOW, renamed.clone());
        }
        let all = providers(Some(d.path()), NOTHING, NOW);
        assert_eq!(windows(&all[0]), [known(6.0, 60, NOW), known(24.0, 3000, NOW)]);
        assert_eq!(windows(&all[1]), NOTHING);
        assert_eq!(windows(&all[2]), windows(&all[0]));
    }

    #[test]
    fn missing_broken_or_odd_t3_caches_read_as_unknown() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("claudeAgent.json"), "{ half").unwrap();
        std::fs::write(d.path().join("antigravity.json"), r#"{"displayName":"no usage yet"}"#).unwrap();
        t3_file(d.path(), "codex.json", NOW, json!([{ "id": "primary", "usedPercent": "8" }, { "id": "secondary", "usedPercent": 4 }]));
        for dir in [Some(d.path()), None] {
            assert!(providers(dir, NOTHING, NOW).iter().all(|p| windows(p) == NOTHING));
        }
    }

    #[test]
    fn a_t3_window_that_ended_is_reset_and_one_without_a_reset_time_lasts_its_full_length() {
        let d = tempfile::tempdir().unwrap();
        t3_file(d.path(), "codex.json", NOW - 10 * MIN, json!([
            t3("primary", "session", 90.0, -1),
            { "id": "secondary", "kind": "weekly", "usedPercent": 0, "windowDurationMins": 10080 },
        ]));
        assert_eq!(windows(&providers(Some(d.path()), NOTHING, NOW)[2]), [
            LimitWindow::Reset { reset_at_ms: NOW - MIN, captured_at_ms: NOW - 10 * MIN },
            known(0.0, 10070, NOW - 10 * MIN),
        ]);
    }

    #[test]
    fn claude_takes_each_window_from_the_fresher_source() {
        let d = tempfile::tempdir().unwrap();
        t3_file(d.path(), "claudeAgent.json", NOW - 5 * MIN, json!([t3("five_hour", "session", 6.0, 60), t3("seven_day", "weekly", 24.0, 3000)]));
        let status_line = [known(9.0, 60, NOW - MIN), known(20.0, 3000, NOW - 9 * MIN)];
        let all = providers(Some(d.path()), status_line, NOW);
        assert_eq!(windows(&all[0]), [known(9.0, 60, NOW - MIN), known(24.0, 3000, NOW - 5 * MIN)]);
        assert_eq!(windows(&all[1]), NOTHING);
        assert_eq!(windows(&providers(None, status_line, NOW)[0]), status_line);
    }

    /// Reads this PC's real T3 Code caches; prints only the limit windows.
    /// Run: cargo test real_t3_caches -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_t3_caches() {
        let now = chrono::Utc::now().timestamp_millis();
        for p in providers(t3_caches_dir().as_deref(), NOTHING, now) {
            println!("{} 5h {:?} | week {:?}", p.name, p.five_hour, p.seven_day);
            assert!(windows(&p).iter().all(|w| *w != LimitWindow::Unknown), "{}", p.name);
        }
    }

    /// Connecting makes Claude Code run the command in every open session at once, idle ones included.
    #[test]
    fn an_idle_session_first_seen_after_a_busy_one_does_not_lower_the_percentage() {
        let d = tempfile::tempdir().unwrap();
        statusline(Some(d.path()), &input("busy", 900, window(85.0, 60), window(60.0, 3000)), NOW);
        let line = statusline(Some(d.path()), &input("idle", 100, window(20.0, 60), window(40.0, 3000)), NOW + 5);
        assert!(line.starts_with("5h 85%") && line.ends_with("week 60%"), "{line}");
        // Once the idle session gets a reply, its number is the newest.
        statusline(Some(d.path()), &input("idle", 120, window(86.0, 60), window(61.0, 3000)), NOW + MIN);
        assert_eq!(five_hour(d.path(), NOW + MIN), known(86.0, 60, NOW + MIN));
    }

    #[test]
    fn the_first_reply_of_a_new_session_counts_at_once() {
        let d = tempfile::tempdir().unwrap();
        statusline(Some(d.path()), &input("old", 900, window(85.0, 60), Value::Null), NOW);
        statusline(Some(d.path()), &input("new", 3, window(86.0, 60), Value::Null), NOW + MIN);
        assert_eq!(five_hour(d.path(), NOW + MIN), known(86.0, 60, NOW + MIN));
        statusline(Some(d.path()), &input("next window", 3, window(1.0, 361), Value::Null), NOW + 61 * MIN);
        assert_eq!(five_hour(d.path(), NOW + 61 * MIN), known(1.0, 361, NOW + 61 * MIN));
    }

    #[test]
    fn a_percentage_that_really_dropped_is_shown_after_the_next_reply() {
        let d = tempfile::tempdir().unwrap();
        statusline(Some(d.path()), &input("s", 10, window(85.0, 60), Value::Null), NOW);
        statusline(Some(d.path()), &input("s", 11, window(5.0, 60), Value::Null), NOW + MIN);
        assert_eq!(five_hour(d.path(), NOW + MIN), known(5.0, 60, NOW + MIN));
    }

    /// The resumed copy counts its API time from zero. The first terminal stays open and repeats its last numbers.
    #[test]
    fn a_session_resumed_in_a_second_terminal_is_not_overwritten_by_the_idle_first_one() {
        let d = tempfile::tempdir().unwrap();
        let first_terminal = input("s", 100, window(20.0, 60), Value::Null);
        statusline(Some(d.path()), &first_terminal, NOW);
        statusline(Some(d.path()), &input("s", 5, window(50.0, 60), Value::Null), NOW + MIN);
        statusline(Some(d.path()), &input("s", 9, window(52.0, 60), Value::Null), NOW + 2 * MIN);
        let line = statusline(Some(d.path()), &first_terminal, NOW + 3 * MIN);
        assert!(line.starts_with("5h 52%"), "{line}");
        assert_eq!(five_hour(d.path(), NOW + 3 * MIN), known(52.0, 60, NOW + 2 * MIN));
    }

    /// Claude Code cancels a run when a newer one starts, which can leave its staging file behind.
    #[test]
    fn staging_files_of_cancelled_runs_are_deleted_when_old() {
        let d = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(9 * 24 * 60 * 60);
        for name in ["a-b.123.json", "a-b.123.json.tmp", "my.notes.json"] {
            std::fs::File::create(d.path().join(name)).unwrap().set_modified(old).unwrap();
        }
        delete_old_reports(d.path());
        let left: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["my.notes.json"]);
    }
}
