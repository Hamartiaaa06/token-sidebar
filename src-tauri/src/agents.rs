//! Which agents are running: T3 Code's state database (read-only), plus Claude Code and Codex CLIs run outside it.
//! Polls every 2 s and emits `agents-updated` when something changed.
//!
//! T3 Code tables used (`~/.t3/userdata/statev2.sqlite`, all prefixed `orchestration_v2_projection_`):
//! `threads`, `runs`, `subagents`, `runtime_requests`, `turn_items`.
use crate::model::{AgentEntry, AgentSource, AgentStatus, AgentsSnapshot, EVENT_AGENTS_UPDATED};
use crate::sessions::{self, LiveSession};
use chrono::DateTime;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

const EVERY: Duration = Duration::from_secs(2);
const RECENT: usize = 6;
/// Run states that mean the agent is not finished. Subagents also use "pending".
const ACTIVE: &str = "'pending','preparing','queued','starting','running','waiting'";

/// An entry and the id of the agent that started it, used to list it under that agent.
#[derive(Debug, Clone)]
pub struct Found {
    entry: AgentEntry,
    parent_id: Option<String>,
}

fn epoch_ms(iso: Option<String>) -> Option<i64> {
    DateTime::parse_from_rfc3339(&iso?).ok().map(|t| t.timestamp_millis())
}

fn provider_of(model: Option<&str>, driver: Option<&str>) -> &'static str {
    let by = |text: &str| {
        let t = text.to_ascii_lowercase();
        if t.starts_with("claude") {
            Some("Claude")
        } else if t.starts_with("gemini") || t.starts_with("antigravity") {
            Some("Gemini")
        } else if t.starts_with("gpt") || t.starts_with("codex") {
            Some("GPT Astra")
        } else {
            None
        }
    };
    model.and_then(by).or_else(|| driver.and_then(by)).unwrap_or("CLI")
}

/// `None` for states that are neither running nor worth listing as finished.
fn status_of(raw: &str) -> Option<AgentStatus> {
    match raw {
        "preparing" | "starting" | "running" => Some(AgentStatus::Working),
        "pending" | "queued" | "waiting" => Some(AgentStatus::Waiting),
        "completed" => Some(AgentStatus::Completed),
        "failed" => Some(AgentStatus::Failed),
        "cancelled" | "interrupted" => Some(AgentStatus::Cancelled),
        _ => None,
    }
}

fn is_active(status: AgentStatus) -> bool {
    matches!(status, AgentStatus::Working | AgentStatus::Waiting | AgentStatus::NeedsInput)
}

fn activity_text(kind: &str, tool: Option<&str>) -> Option<String> {
    let text = match kind {
        "command_execution" => "Running a command",
        "file_change" => "Editing files",
        "web_search" => "Searching the web",
        "reasoning" => "Thinking",
        "assistant_message" => "Writing a reply",
        "todo_list" => "Planning",
        "subagent" => "Running a subagent",
        "dynamic_tool" => return tool.map(|t| format!("Using {}", t.rsplit("__").next().unwrap_or(t))),
        _ => return None,
    };
    Some(text.into())
}

/// Read-only, and it gives up quickly instead of waiting on T3 Code.
fn open(db: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(Duration::from_millis(200))?;
    Ok(conn)
}

/// One row per thread that has a run: the run in progress if there is one, else the latest.
fn threads(conn: &Connection, now_ms: i64) -> rusqlite::Result<Vec<Found>> {
    let sql = format!(
        "SELECT t.thread_id, t.title, r.run_id, r.status, r.provider, r.requested_at, r.completed_at,
                json_extract(r.payload_json, '$.modelSelection.model'),
                json_extract(r.payload_json, '$.startedAt'),
                CASE WHEN json_extract(t.payload_json, '$.lineage.relationshipToParent') = 'subagent'
                     THEN json_extract(t.payload_json, '$.lineage.parentThreadId') END,
                p.title,
                (SELECT q.kind FROM orchestration_v2_projection_runtime_requests q
                  WHERE q.thread_id = t.thread_id AND q.status = 'pending'
                    AND r.status IN ({ACTIVE}) AND r.completed_at IS NULL
                    AND q.resolved_at IS NULL AND julianday(q.created_at) >= julianday(r.requested_at)
                    AND q.kind NOT IN ('auth_refresh', 'dynamic_tool_call') LIMIT 1)
           FROM orchestration_v2_projection_threads t
           JOIN orchestration_v2_projection_runs r ON r.run_id = (
                SELECT run_id FROM orchestration_v2_projection_runs
                 WHERE thread_id = t.thread_id AND status != 'rolled_back'
                 ORDER BY ordinal DESC LIMIT 1)
           LEFT JOIN orchestration_v2_projection_threads p
             ON p.thread_id = json_extract(t.payload_json, '$.lineage.parentThreadId')
          WHERE t.deleted_at IS NULL AND (r.completed_at IS NULL OR r.status NOT IN ({ACTIVE}))"
    );
    let mut last_item = conn.prepare(
        "SELECT type, json_extract(payload_json, '$.toolName'), updated_at
           FROM orchestration_v2_projection_turn_items
          WHERE thread_id = ?1 AND run_id = ?2 AND type NOT IN ('user_message', 'checkpoint')
          ORDER BY ordinal DESC LIMIT 1",
    )?;
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let thread_id: String = row.get(0)?;
        let run_id: String = row.get(2)?;
        let request: Option<String> = row.get(11)?;
        let status = match &request {
            Some(_) => AgentStatus::NeedsInput,
            None => match status_of(&row.get::<_, String>(3)?) {
                Some(s) => s,
                None => continue,
            },
        };
        let model: Option<String> = row.get(7)?;
        let driver: String = row.get(4)?;
        let started = epoch_ms(row.get(8)?).or(epoch_ms(row.get(5)?)).unwrap_or(now_ms);
        let mut updated = epoch_ms(row.get(6)?).unwrap_or(started);
        let detail = if let Some(kind) = &request {
            Some(if kind == "user_input" { "Needs your answer" } else { "Needs approval" }.to_string())
        } else if is_active(status) {
            let item = last_item
                .query_row([&thread_id, &run_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)))
                .optional()?;
            item.and_then(|(kind, tool, at)| {
                updated = epoch_ms(at).map_or(updated, |t| t.max(updated));
                activity_text(&kind, tool.as_deref())
            })
        } else {
            stop_text(status, &row.get::<_, String>(3)?)
        };
        let parent_id: Option<String> = row.get(9)?;
        found.push(Found {
            entry: AgentEntry {
                id: thread_id,
                title: row.get(1)?,
                provider: provider_of(model.as_deref(), Some(&driver)).into(),
                model,
                status,
                detail,
                source: AgentSource::T3,
                is_subagent: parent_id.is_some(),
                parent_title: if parent_id.is_some() { row.get(10)? } else { None },
                started_at_ms: started,
                updated_at_ms: updated,
            },
            parent_id,
        });
    }
    Ok(found)
}

fn stop_text(status: AgentStatus, raw: &str) -> Option<String> {
    match status {
        AgentStatus::Failed => Some("Run failed".into()),
        AgentStatus::Cancelled if raw == "interrupted" => Some("Interrupted".into()),
        _ => None,
    }
}

/// Subagents a provider runs itself (Claude's Task tool and the like). They have no runs of their own.
/// The ones T3 Code delegates ("app_owned") are threads with runs, so `threads` lists them.
fn native_subagents(conn: &Connection, now_ms: i64) -> rusqlite::Result<Vec<Found>> {
    let sql = format!(
        "SELECT s.subagent_id, s.status, s.driver, s.started_at, s.completed_at, s.updated_at,
                json_extract(s.payload_json, '$.title'), json_extract(s.payload_json, '$.model'),
                json_extract(s.payload_json, '$.progress'), s.thread_id, t.title
           FROM orchestration_v2_projection_subagents s
           JOIN orchestration_v2_projection_threads t ON t.thread_id = s.thread_id
          WHERE s.origin = 'provider_native' AND t.deleted_at IS NULL
            AND (s.status NOT IN ({ACTIVE}) OR (s.completed_at IS NULL AND
                 (s.run_id IS NULL OR EXISTS (SELECT 1 FROM orchestration_v2_projection_runs r
                   WHERE r.run_id = s.run_id AND r.status IN ({ACTIVE}) AND r.completed_at IS NULL))))
          ORDER BY s.status IN ({ACTIVE}) DESC, s.updated_at DESC LIMIT 100"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row: &Row| {
        let raw: String = row.get(1)?;
        let Some(status) = status_of(&raw) else { return Ok(None) };
        let driver: Option<String> = row.get(2)?;
        let model: Option<String> = row.get(7)?;
        let title: Option<String> = row.get(6)?;
        let progress: Option<String> = row.get(8)?;
        let started = epoch_ms(row.get(3)?).or(epoch_ms(row.get(5)?)).unwrap_or(now_ms);
        let updated = epoch_ms(row.get(4)?).or(epoch_ms(row.get(5)?)).unwrap_or(started);
        Ok(Some(Found {
            entry: AgentEntry {
                id: row.get(0)?,
                provider: provider_of(model.as_deref(), driver.as_deref()).into(),
                model,
                status,
                detail: if is_active(status) { progress.filter(|p| Some(p) != title.as_ref()) } else { stop_text(status, &raw) },
                title: title.unwrap_or_else(|| "Subagent".into()),
                source: AgentSource::T3,
                is_subagent: true,
                parent_title: Some(row.get(10)?),
                started_at_ms: started,
                updated_at_ms: updated,
            },
            parent_id: Some(row.get(9)?),
        }))
    })?;
    rows.filter_map(Result::transpose).collect()
}

/// Everything T3 Code's database knows. An error means "could not read right now".
pub fn read_t3(db: &Path, now_ms: i64) -> rusqlite::Result<Vec<Found>> {
    let mut db_conn = open(db)?;
    let conn = db_conn.transaction()?;
    let mut found = threads(&conn, now_ms)?;
    found.extend(native_subagents(&conn, now_ms)?);
    Ok(found)
}

/// Claude Code sessions started outside T3 Code that are busy or waiting on the user.
fn claude_cli(live: Vec<LiveSession>, title: impl Fn(&str) -> Option<String>) -> Vec<Found> {
    live.into_iter()
        .filter(|s| s.entrypoint.as_deref() != Some("t3-code"))
        .filter_map(|s| {
            let status = match s.status.as_str() {
                "busy" => AgentStatus::Working,
                "waiting" => AgentStatus::NeedsInput,
                _ => return None,
            };
            let folder = s.cwd.rsplit(['\\', '/']).find(|p| !p.is_empty()).map(str::to_string);
            let title = s.name.or_else(|| title(&s.session_id)).or(folder).unwrap_or_else(|| "Claude Code".into());
            Some(Found {
                entry: AgentEntry {
                    id: format!("claude-{}", s.session_id),
                    title,
                    provider: "Claude".into(),
                    model: None,
                    status,
                    detail: (status == AgentStatus::NeedsInput).then(|| "Needs your answer".into()),
                    source: AgentSource::ClaudeCli,
                    is_subagent: false,
                    parent_title: None,
                    started_at_ms: s.since_ms,
                    updated_at_ms: s.since_ms,
                },
                parent_id: None,
            })
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct Proc {
    pid: u32,
    parent: u32,
    /// Lowercase file name.
    exe: String,
}

fn processes() -> Vec<Proc> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    let mut found = Vec::new();
    // SAFETY: the snapshot handle is checked and closed, and `entry` is a live local with its size set.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let exe = String::from_utf16_lossy(&entry.szExeFile[..end]).to_ascii_lowercase();
            found.push(Proc { pid: entry.th32ProcessID, parent: entry.th32ParentProcessID, exe });
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

/// Pids of processes that neither T3 Code nor another codex started.
fn standalone_processes(procs: &[Proc], t3_pid: Option<u32>) -> HashSet<u32> {
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let owned = |p: &Proc| {
        let mut seen = HashSet::new();
        let mut at = p.parent;
        // Reused pids can make the chain loop.
        while seen.insert(at) {
            if Some(at) == t3_pid {
                return true;
            }
            let Some(parent) = by_pid.get(&at) else { return false };
            if matches!(parent.exe.as_str(), "codex.exe" | "t3 code.exe" | "t3code.exe") {
                return true;
            }
            at = parent.parent;
        }
        false
    };
    procs.iter().filter(|p| !owned(p)).map(|p| p.pid).collect()
}

/// A process says nothing about whether it is busy, so it is listed as waiting, never as working.
fn codex_cli(pids: &[u32], now_ms: i64) -> Vec<Found> {
    pids.iter()
        .map(|&pid| {
            // FILETIME counts 100 ns from 1601.
            let started = sessions::process_start(pid).map_or(now_ms, |t| (t / 10_000) as i64 - 11_644_473_600_000);
            Found {
                entry: AgentEntry {
                    id: format!("codex-{pid}"),
                    title: "Codex CLI".into(),
                    provider: "GPT Astra".into(),
                    model: None,
                    status: AgentStatus::Waiting,
                    detail: Some("Process running".into()),
                    source: AgentSource::CodexCli,
                    is_subagent: false,
                    parent_title: None,
                    started_at_ms: started,
                    updated_at_ms: started,
                },
                parent_id: None,
            }
        })
        .collect()
}

/// Splits into active (needing input first, then newest, subagents under their parent) and recent.
fn assemble(found: Vec<Found>, now_ms: i64, t3_found: bool) -> AgentsSnapshot {
    let (mut active, mut recent): (Vec<Found>, Vec<Found>) = found.into_iter().partition(|f| is_active(f.entry.status));
    let rank = |s: AgentStatus| match s {
        AgentStatus::NeedsInput => 0,
        AgentStatus::Working => 1,
        _ => 2,
    };
    active.sort_by(|a, b| (rank(a.entry.status), -a.entry.started_at_ms, &a.entry.id).cmp(&(rank(b.entry.status), -b.entry.started_at_ms, &b.entry.id)));
    recent.sort_by(|a, b| (-a.entry.updated_at_ms, &a.entry.id).cmp(&(-b.entry.updated_at_ms, &b.entry.id)));
    recent.truncate(RECENT);

    let ids: HashSet<String> = active.iter().map(|f| f.entry.id.clone()).collect();
    let mut children: HashMap<String, Vec<Found>> = HashMap::new();
    let mut roots = Vec::new();
    for f in active {
        match &f.parent_id {
            Some(p) if ids.contains(p) => children.entry(p.clone()).or_default().push(f),
            _ => roots.push(f),
        }
    }
    let mut ordered = Vec::new();
    let mut stack: Vec<Found> = roots.into_iter().rev().collect();
    while let Some(f) = stack.pop() {
        stack.extend(children.remove(&f.entry.id).unwrap_or_default().into_iter().rev());
        ordered.push(f.entry);
    }
    let count = |s: AgentStatus| ordered.iter().filter(|a| a.status == s).count() as u32;
    AgentsSnapshot {
        generated_at_ms: now_ms,
        working_count: count(AgentStatus::Working),
        needs_input_count: count(AgentStatus::NeedsInput),
        active: ordered,
        recent: recent.into_iter().map(|f| f.entry).collect(),
        t3_found,
    }
}

/// The pid of the T3 Code server, and whether it is still running. `None` when T3 Code does not say.
fn t3_server(userdata: &Path) -> Option<(u32, bool)> {
    let v: Value = serde_json::from_slice(&std::fs::read(userdata.join("server-runtime.json")).ok()?).ok()?;
    let pid = u32::try_from(v["pid"].as_u64()?).ok()?;
    Some((pid, sessions::process_start(pid).is_some()))
}

struct Sources {
    userdata: PathBuf,
    sessions: PathBuf,
    /// The last successful database read, shown again while T3 Code has the database busy.
    t3: Vec<Found>,
}

impl Sources {
    fn new() -> Self {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        Self { userdata: home.join(".t3").join("userdata"), sessions: home.join(".claude").join("sessions"), t3: Vec::new() }
    }

    fn collect(&mut self, now_ms: i64) -> AgentsSnapshot {
        let db = self.userdata.join("statev2.sqlite");
        let t3_found = db.is_file();
        if !t3_found {
            self.t3.clear();
        } else if let Ok(found) = read_t3(&db, now_ms) {
            self.t3 = found;
        }
        let server = t3_server(&self.userdata);
        let mut found = self.t3.clone();
        // A server that stopped mid-run leaves its rows saying "running".
        if server.is_some_and(|(_, alive)| !alive) {
            found.retain(|f| !is_active(f.entry.status));
        }
        let t3_pid = server.filter(|(_, alive)| *alive).map(|(pid, _)| pid);
        let procs = processes();
        let standalone = standalone_processes(&procs, t3_pid);
        let live = sessions::live(&self.sessions).into_iter()
            .filter(|s| procs.is_empty() || standalone.contains(&s.pid)).collect();
        found.extend(claude_cli(live, crate::refresh::session_title));
        let codex = procs.iter().filter(|p| p.exe == "codex.exe" && standalone.contains(&p.pid))
            .map(|p| p.pid).collect::<Vec<_>>();
        found.extend(codex_cli(&codex, now_ms));
        assemble(found, now_ms, t3_found)
    }
}

static LATEST: Mutex<Option<AgentsSnapshot>> = Mutex::new(None);

fn latest() -> MutexGuard<'static, Option<AgentsSnapshot>> {
    LATEST.lock().unwrap_or_else(|p| p.into_inner())
}

fn changed(old: Option<&AgentsSnapshot>, new: &AgentsSnapshot) -> bool {
    old.is_none_or(|o| AgentsSnapshot { generated_at_ms: new.generated_at_ms, ..o.clone() } != *new)
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let app = app.clone();
    std::thread::Builder::new().name("agents".into()).spawn(move || {
        let mut sources = Sources::new();
        loop {
            let next = sources.collect(chrono::Utc::now().timestamp_millis());
            let emit = changed(latest().as_ref(), &next);
            *latest() = Some(next);
            if emit {
                let _ = app.emit(EVENT_AGENTS_UPDATED, ());
            }
            crate::monitor::flush(&app);
            std::thread::sleep(EVERY);
        }
    })?;
    Ok(())
}

#[tauri::command]
pub fn get_agents() -> Result<AgentsSnapshot, String> {
    Ok(latest().clone().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_957_000_000;

    /// The columns this module reads, with the names and types of T3 Code's real tables.
    const SCHEMA: &str = "
        CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT NOT NULL, title TEXT NOT NULL,
            default_provider TEXT NOT NULL, runtime_mode TEXT NOT NULL, interaction_mode TEXT NOT NULL, active_provider_thread_id TEXT,
            created_at TEXT NOT NULL, updated_at TEXT NOT NULL, archived_at TEXT, deleted_at TEXT, payload_json TEXT NOT NULL,
            provider_instance_id TEXT, fork_run_ids_json TEXT);
        CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, ordinal INTEGER NOT NULL,
            provider TEXT NOT NULL, provider_thread_id TEXT, status TEXT NOT NULL, requested_at TEXT NOT NULL, completed_at TEXT,
            payload_json TEXT NOT NULL, provider_instance_id TEXT);
        CREATE TABLE orchestration_v2_projection_subagents (subagent_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, run_id TEXT,
            parent_node_id TEXT NOT NULL, provider TEXT NOT NULL, provider_thread_id TEXT, child_thread_id TEXT, origin TEXT NOT NULL,
            status TEXT NOT NULL, started_at TEXT, completed_at TEXT, updated_at TEXT NOT NULL, payload_json TEXT NOT NULL,
            driver TEXT, provider_instance_id TEXT, completion_delivery_state TEXT);
        CREATE TABLE orchestration_v2_projection_runtime_requests (runtime_request_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL,
            node_id TEXT NOT NULL, provider_turn_id TEXT, kind TEXT NOT NULL, status TEXT NOT NULL, created_at TEXT NOT NULL,
            resolved_at TEXT, payload_json TEXT NOT NULL);
        CREATE TABLE orchestration_v2_projection_turn_items (turn_item_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, run_id TEXT,
            node_id TEXT, provider_thread_id TEXT, provider_turn_id TEXT, parent_item_id TEXT, ordinal INTEGER NOT NULL,
            type TEXT NOT NULL, status TEXT NOT NULL, updated_at TEXT NOT NULL, payload_json TEXT NOT NULL,
            inline_work_output INTEGER NOT NULL DEFAULT 0);";

    fn iso(minutes_ago: i64) -> String {
        DateTime::from_timestamp_millis(NOW - minutes_ago * 60_000).unwrap().to_rfc3339()
    }

    struct Db {
        dir: tempfile::TempDir,
        conn: Connection,
    }

    impl Db {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let conn = Connection::open(dir.path().join("statev2.sqlite")).unwrap();
            conn.pragma_update(None, "journal_mode", "WAL").unwrap();
            conn.execute_batch(SCHEMA).unwrap();
            Self { dir, conn }
        }
        fn thread(&self, id: &str, title: &str, parent: Option<&str>) {
            let lineage = serde_json::json!({ "lineage": { "parentThreadId": parent, "relationshipToParent": parent.map(|_| "subagent") } });
            self.conn
                .execute(
                    "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title, default_provider, runtime_mode,
                     interaction_mode, created_at, updated_at, payload_json) VALUES (?1, 'p', ?2, 'claudeAgent', 'auto', 'default', '', '', ?3)",
                    (id, title, lineage.to_string()),
                )
                .unwrap();
        }
        fn run(&self, thread: &str, ordinal: i64, status: &str, driver: &str, model: &str, minutes_ago: i64) {
            let done = matches!(status, "completed" | "failed" | "cancelled" | "interrupted").then(|| iso(minutes_ago));
            let payload = serde_json::json!({ "modelSelection": { "model": model }, "startedAt": iso(minutes_ago + 1) });
            self.conn
                .execute(
                    "INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider, status, requested_at, completed_at, payload_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    (format!("{thread}:{ordinal}"), thread, ordinal, driver, status, iso(minutes_ago + 1), done, payload.to_string()),
                )
                .unwrap();
        }
        fn read(&self) -> AgentsSnapshot {
            assemble(read_t3(&self.dir.path().join("statev2.sqlite"), NOW).unwrap(), NOW, true)
        }
    }

    fn ids(list: &[AgentEntry]) -> Vec<&str> {
        list.iter().map(|a| a.id.as_str()).collect()
    }

    #[test]
    fn counts_active_agents_and_lists_subagents_under_their_parent() {
        let db = Db::new();
        db.thread("parent", "Lead", None);
        db.run("parent", 1, "completed", "claudeAgent", "claude-sonnet-5-6", 60);
        db.run("parent", 2, "running", "claudeAgent", "claude-sonnet-5-6", 10);
        db.thread("child", "Review", Some("parent"));
        db.run("child", 1, "running", "codex", "gpt-6.3-astra", 2);
        db.thread("other", "Gem", None);
        db.run("other", 1, "running", "antigravity", "gemini-4-neon", 5);
        db.conn
            .execute(
                "INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id, run_id, ordinal, type, status, updated_at, payload_json)
                 VALUES ('i', 'parent', 'parent:2', 1, 'dynamic_tool', 'running', ?1, '{\"toolName\":\"mcp__x__Read\"}')",
                [iso(1)],
            )
            .unwrap();

        let s = db.read();
        assert_eq!((s.working_count, s.needs_input_count), (3, 0));
        // "other" is newer than "parent"; the child follows its parent although it is the newest.
        assert_eq!(ids(&s.active), ["other", "parent", "child"]);
        let [gem, lead, child] = &s.active[..] else { panic!() };
        assert_eq!((gem.provider.as_str(), lead.provider.as_str(), child.provider.as_str()), ("Gemini", "Claude", "GPT Astra"));
        assert_eq!((child.is_subagent, child.parent_title.as_deref()), (true, Some("Lead")));
        assert!(!lead.is_subagent);
        assert_eq!(lead.detail.as_deref(), Some("Using Read"));
        assert_eq!((lead.started_at_ms, lead.updated_at_ms), (NOW - 11 * 60_000, NOW - 60_000));
        assert!(s.recent.is_empty(), "a thread that is running again is not also recent");
    }

    #[test]
    fn a_pending_question_needs_input_but_an_auth_refresh_does_not() {
        let db = Db::new();
        for (id, kind, status) in [("asks", "user_input", "pending"), ("auth", "auth_refresh", "pending"), ("answered", "user_input", "resolved")] {
            db.thread(id, id, None);
            db.run(id, 1, "running", "claudeAgent", "claude-opus-5-6", 1);
            db.conn
                .execute(
                    "INSERT INTO orchestration_v2_projection_runtime_requests (runtime_request_id, thread_id, node_id, kind, status, created_at, payload_json)
                     VALUES (?1, ?1, 'n', ?2, ?3, ?4, '{}')",
                    (id, kind, status, iso(1)),
                )
                .unwrap();
        }
        let s = db.read();
        assert_eq!((s.needs_input_count, s.working_count), (1, 2));
        assert_eq!(s.active[0].id, "asks");
        assert_eq!(s.active[0].detail.as_deref(), Some("Needs your answer"));
    }

    #[test]
    fn stale_requests_and_superseded_runs_do_not_revive_threads() {
        let db = Db::new();
        for (id, status) in [("done", "completed"), ("new", "running")] {
            db.thread(id, id, None);
            db.run(id, 1, "running", "codex", "gpt", 10);
            db.run(id, 2, status, "codex", "gpt", 1);
            db.conn.execute("INSERT INTO orchestration_v2_projection_runtime_requests
                VALUES (?1, ?1, 'n', NULL, 'user_input', 'pending', ?2, NULL, '{}')", (id, iso(8))).unwrap();
        }
        let s = db.read();
        assert_eq!(ids(&s.active), ["new"]);
        assert_eq!(s.working_count, 1);
        assert_eq!(ids(&s.recent), ["done"]);
    }

    #[test]
    fn wal_reader_sees_only_committed_data_and_cannot_write() {
        let db = Db::new();
        db.thread("a", "A", None);
        db.run("a", 1, "running", "codex", "gpt", 1);
        db.conn.execute_batch("BEGIN IMMEDIATE; DELETE FROM orchestration_v2_projection_runs").unwrap();
        assert_eq!(db.read().working_count, 1);
        let reader = open(&db.dir.path().join("statev2.sqlite")).unwrap();
        db.conn.execute_batch("COMMIT").unwrap();
        assert!(reader.execute_batch("CREATE TABLE bad(x)").is_err());
        assert_eq!(db.read().working_count, 0);
    }

    #[test]
    fn recent_is_newest_first_and_limited_and_deleted_threads_are_left_out() {
        let db = Db::new();
        for i in 1..=8 {
            db.thread(&format!("t{i}"), "Done", None);
            let status = match i {
                2 => "failed",
                3 => "interrupted",
                _ => "completed",
            };
            db.run(&format!("t{i}"), 1, status, "claudeAgent", "claude-haiku-5-5", i);
        }
        db.conn.execute("UPDATE orchestration_v2_projection_threads SET deleted_at = 'x' WHERE thread_id = 't1'", []).unwrap();
        let s = db.read();
        assert_eq!(ids(&s.recent), ["t2", "t3", "t4", "t5", "t6", "t7"]);
        assert_eq!((s.recent[0].status, s.recent[0].detail.as_deref()), (AgentStatus::Failed, Some("Run failed")));
        assert_eq!((s.recent[1].status, s.recent[1].detail.as_deref()), (AgentStatus::Cancelled, Some("Interrupted")));
        assert!(s.active.is_empty());
    }

    #[test]
    fn provider_native_subagents_are_listed_and_app_owned_rows_are_not_listed_twice() {
        let db = Db::new();
        db.thread("lead", "Lead", None);
        db.run("lead", 1, "waiting", "claudeAgent", "claude-sonnet-5-6", 3);
        for (id, origin) in [("native", "provider_native"), ("owned", "app_owned")] {
            db.conn
                .execute(
                    "INSERT INTO orchestration_v2_projection_subagents (subagent_id, thread_id, parent_node_id, provider, origin, status, started_at, updated_at, payload_json, driver)
                     VALUES (?1, 'lead', 'n', 'claudeAgent', ?2, 'running', ?3, ?3, '{\"title\":\"Look it up\",\"model\":\"claude-haiku-5-5\"}', 'claudeAgent')",
                    (id, origin, iso(1)),
                )
                .unwrap();
        }
        let s = db.read();
        assert_eq!(ids(&s.active), ["lead", "native"]);
        assert_eq!(s.active[0].status, AgentStatus::Waiting);
        assert_eq!((s.active[1].is_subagent, s.active[1].parent_title.as_deref()), (true, Some("Lead")));
        assert_eq!((s.working_count, s.needs_input_count), (1, 0));
    }

    #[test]
    fn a_missing_database_is_empty_not_an_error_and_is_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let mut sources = Sources { userdata: dir.path().to_path_buf(), sessions: dir.path().join("sessions"), t3: Vec::new() };
        let s = sources.collect(NOW);
        assert!(!s.t3_found && s.recent.is_empty() && s.active.iter().all(|a| a.source != AgentSource::T3));
        assert!(!dir.path().join("statev2.sqlite").exists());
    }

    #[test]
    fn a_stopped_t3_server_leaves_nothing_active() {
        let db = Db::new();
        db.thread("a", "Stale", None);
        db.run("a", 1, "running", "claudeAgent", "claude-sonnet-5-6", 1);
        // Never a real pid: Windows pids are multiples of four.
        std::fs::write(db.dir.path().join("server-runtime.json"), r#"{"pid":4294967291}"#).unwrap();
        let mut sources = Sources { userdata: db.dir.path().to_path_buf(), sessions: db.dir.path().join("sessions"), t3: Vec::new() };
        let s = sources.collect(NOW);
        assert!(s.t3_found && s.active.iter().all(|a| a.source != AgentSource::T3));
    }

    #[test]
    fn only_cli_sessions_outside_t3_that_are_doing_something_count() {
        let session = |id: &str, entrypoint: &str, status: &str| LiveSession {
            pid: 1,
            session_id: id.into(),
            cwd: "C:\\work\\App".into(),
            name: None,
            entrypoint: Some(entrypoint.into()),
            status: status.into(),
            since_ms: NOW,
        };
        let found = claude_cli(
            vec![session("a", "cli", "busy"), session("b", "t3-code", "busy"), session("c", "cli", "idle"), session("d", "cli", "waiting")],
            |id| (id == "d").then(|| "From the log".to_string()),
        );
        let got: Vec<_> = found.iter().map(|f| (f.entry.title.as_str(), f.entry.status)).collect();
        assert_eq!(got, [("App", AgentStatus::Working), ("From the log", AgentStatus::NeedsInput)]);
    }

    #[test]
    fn codex_started_by_t3_or_by_codex_is_not_standalone() {
        let p = |pid, parent, exe: &str| Proc { pid, parent, exe: exe.into() };
        let procs = [
            p(100, 1, "codex.exe"),      // T3's server is its parent
            p(200, 5, "node.exe"),
            p(204, 200, "codex.exe"),    // standalone, through npm
            p(208, 204, "codex.exe"),    // its child
            p(300, 1, "cmd.exe"),
            p(302, 300, "claude.exe"),
            p(304, 300, "codex.exe"),    // under a shell T3 started
        ];
        assert_eq!(standalone_processes(&procs, Some(1)), HashSet::from([200, 204]));
        assert!(processes().iter().any(|p| p.pid == std::process::id()));
    }

    #[test]
    fn only_a_real_change_is_announced() {
        let a = assemble(Vec::new(), NOW, true);
        assert!(changed(None, &a));
        assert!(!changed(Some(&a), &AgentsSnapshot { generated_at_ms: NOW + 2000, ..a.clone() }));
        assert!(changed(Some(&a), &AgentsSnapshot { t3_found: false, ..a.clone() }));
    }

    /// Reads the real T3 database and sessions; prints what the monitor would show.
    /// Run: cargo test real_agents -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_agents() {
        let mut sources = Sources::new();
        let t = std::time::Instant::now();
        let s = sources.collect(chrono::Utc::now().timestamp_millis());
        println!("collect {:?}, t3 found {}, working {}, needs input {}", t.elapsed(), s.t3_found, s.working_count, s.needs_input_count);
        read_t3(&sources.userdata.join("statev2.sqlite"), 0).expect("the real database reads");
        for a in s.active.iter().chain(&s.recent) {
            println!("{:?} {} [{}] sub={} {:?} {}", a.status, a.provider, a.model.as_deref().unwrap_or("-"), a.is_subagent, a.detail, a.title);
        }
    }
}
