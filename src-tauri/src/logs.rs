//! Incremental reader for ~/.claude/projects/**/*.jsonl (read-only).
//! Keeps timestamps, work weights and session titles, and only in memory. Conversation text is never kept.
use chrono::DateTime;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Bytes of the already-read head kept to notice a file that was replaced by a different one.
const HEAD_LEN: usize = 256;

/// Project key (first directory level) to what its logs say.
pub type Projects = BTreeMap<String, ProjectLog>;

#[derive(Debug, Clone, Default)]
pub struct ProjectLog {
    /// The newest working directory the key was made from, else the first one seen.
    pub folder: Option<String>,
    /// Across all logs, however old.
    pub first_active_ms: Option<i64>,
    /// By session id.
    pub sessions: BTreeMap<String, SessionLog>,
    /// (timestamp, work weight) per assistant message since the cutoff.
    pub weights: Vec<(i64, f64)>,
}

#[derive(Debug, Clone, Default)]
pub struct SessionLog {
    /// When work was logged, since the cutoff.
    pub stamps: BTreeSet<i64>,
    pub ai_title: Option<String>,
    pub custom_title: Option<String>,
}

impl SessionLog {
    /// The user's own name for the session beats the generated one.
    pub fn title(&self) -> Option<&str> {
        self.custom_title.as_deref().or(self.ai_title.as_deref())
    }
}

#[derive(Default)]
struct FileState {
    /// End of the last complete line consumed.
    offset: u64,
    head: Vec<u8>,
}

#[derive(Default)]
pub struct LogReader {
    root: PathBuf,
    cutoff_ms: i64,
    projects: Projects,
    /// (message id, request id) already weighed, with its time. More than half of the lines are repeats.
    weighed: HashMap<(String, Option<String>), i64>,
    files: HashMap<PathBuf, FileState>,
    pub root_found: bool,
    pub last_error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<String>,
    session_id: Option<String>,
    cwd: Option<String>,
    request_id: Option<String>,
    message: Option<Msg>,
    ai_title: Option<String>,
    custom_title: Option<String>,
}

#[derive(Deserialize)]
struct Msg {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<f64>,
    output_tokens: Option<f64>,
    cache_creation_input_tokens: Option<f64>,
    cache_read_input_tokens: Option<f64>,
    cache_creation: Option<CacheCreation>,
}

#[derive(Deserialize)]
struct CacheCreation {
    ephemeral_5m_input_tokens: Option<f64>,
    ephemeral_1h_input_tokens: Option<f64>,
}

impl Usage {
    fn weight(&self) -> f64 {
        let n = |v: Option<f64>| v.unwrap_or(0.0).max(0.0);
        let (write5m, write1h) = match &self.cache_creation {
            Some(c) => (n(c.ephemeral_5m_input_tokens), n(c.ephemeral_1h_input_tokens)),
            None => (n(self.cache_creation_input_tokens), 0.0),
        };
        n(self.input_tokens) + write5m * 1.25 + write1h * 2.0 + n(self.cache_read_input_tokens) * 0.1 + n(self.output_tokens) * 5.0
    }
}

fn parse(line: &str) -> Option<Line> {
    // Cheap gate: the largest lines are of other types and never reach serde.
    const KINDS: [&str; 5] = ["user", "assistant", "call-started", "ai-title", "custom-title"];
    if !KINDS.iter().any(|k| line.contains(&format!("\"type\":\"{k}\""))) {
        return None;
    }
    serde_json::from_str::<Line>(line).ok().filter(|l| KINDS.contains(&l.kind.as_str()))
}

/// Claude Code names a project after its folder, with everything but letters and digits as "-".
fn is_key_of(key: &str, folder: &str) -> bool {
    folder.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).eq(key.chars())
}

fn tidy(title: Option<String>) -> Option<String> {
    title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

fn io_msg(path: &Path, e: &std::io::Error) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    format!("Could not read {name}: {:?}", e.kind())
}

impl LogReader {
    pub fn new(root: PathBuf) -> Self {
        Self { root, ..Self::default() }
    }

    pub fn projects(&self) -> &Projects {
        &self.projects
    }

    pub fn files(&self) -> u64 {
        self.files.len() as u64
    }

    fn forget(&mut self) {
        self.projects.clear();
        self.weighed.clear();
        self.files.clear();
    }

    /// Read only the new bytes of each file. Times and weights before `cutoff_ms` are dropped.
    /// `progress` runs after each file, so a long first scan can publish partial results.
    pub fn refresh(&mut self, cutoff_ms: i64, mut progress: impl FnMut(&LogReader)) {
        self.last_error = None;
        self.root_found = self.root.is_dir();
        if !self.root_found {
            return;
        }
        // If the clock went back, times that were dropped are wanted again.
        let clock_went_back = cutoff_ms < self.cutoff_ms;
        self.drop_before(cutoff_ms);
        let mut files: Vec<PathBuf> = walkdir::WalkDir::new(&self.root)
            .min_depth(2)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file() && e.path().extension().is_some_and(|x| x == "jsonl"))
            .map(walkdir::DirEntry::into_path)
            .collect();
        // Shallow files first, so a project is named after its main session, not a subagent log.
        files.sort_by_key(|p| (p.components().count(), p.clone()));
        if clock_went_back || self.pass(&files, &mut progress) {
            self.forget();
            // Silent: publishing half-rebuilt totals would briefly show too little.
            self.pass(&files, &mut |_: &LogReader| {});
        }
    }

    fn drop_before(&mut self, cutoff_ms: i64) {
        self.cutoff_ms = cutoff_ms;
        self.weighed.retain(|_, ts| *ts >= cutoff_ms);
        for p in self.projects.values_mut() {
            p.weights.retain(|(ts, _)| *ts >= cutoff_ms);
            for s in p.sessions.values_mut() {
                s.stamps.retain(|ts| *ts >= cutoff_ms);
            }
        }
    }

    /// One scan over `files`. Returns true when a file no longer matches what was read before.
    fn pass(&mut self, files: &[PathBuf], progress: &mut impl FnMut(&LogReader)) -> bool {
        for path in files {
            match self.read_file(path) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => self.last_error = Some(io_msg(path, &e)),
            }
            progress(self);
        }
        false
    }

    /// Ok(true) means the file was truncated or replaced and a rebuild is needed.
    fn read_file(&mut self, path: &Path) -> std::io::Result<bool> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let (start, mut head) = self.files.get(path).map(|s| (s.offset, s.head.clone())).unwrap_or_default();
        if len < start {
            return Ok(true);
        }
        if !head.is_empty() {
            let mut now = vec![0u8; head.len()];
            file.read_exact(&mut now)?;
            if now != head {
                return Ok(true);
            }
        }
        let mut offset = start;
        let mut result = Ok(());
        if len > start {
            file.seek(SeekFrom::Start(start))?;
            let (key, fallback_session) = self.owner(path);
            let mut reader = BufReader::with_capacity(1 << 20, file);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(_) if buf.last() == Some(&b'\n') => {}
                    // The end, or a partial trailing line: leave it for the next refresh.
                    Ok(_) => break,
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
                if head.len() < HEAD_LEN && offset == head.len() as u64 {
                    head.extend(buf.iter().take(HEAD_LEN - head.len()));
                }
                offset += buf.len() as u64;
                if let Some(line) = std::str::from_utf8(&buf).ok().and_then(parse) {
                    self.take(&key, &fallback_session, line);
                }
            }
        }
        self.files.insert(path.to_path_buf(), FileState { offset, head });
        result.map(|_| false)
    }

    /// Project key, and the session a line belongs to when it does not say:
    /// `<project>/<session>.jsonl` or `<project>/<session>/subagents/<agent>.jsonl`.
    fn owner(&self, path: &Path) -> (String, String) {
        let mut parts = path.strip_prefix(&self.root).unwrap_or(path).components().map(|c| c.as_os_str().to_string_lossy());
        let key = parts.next().unwrap_or_default().into_owned();
        let session = parts.next().unwrap_or_default();
        (key, session.trim_end_matches(".jsonl").to_string())
    }

    fn take(&mut self, key: &str, fallback_session: &str, line: Line) {
        let project = self.projects.entry(key.to_string()).or_default();
        let cwd = line.cwd.filter(|c| !c.trim().is_empty() && (project.folder.is_none() || is_key_of(key, c)));
        project.folder = cwd.or(project.folder.take());
        let session = project.sessions.entry(line.session_id.unwrap_or_else(|| fallback_session.to_string())).or_default();
        match line.kind.as_str() {
            "ai-title" => return session.ai_title = tidy(line.ai_title),
            "custom-title" => return session.custom_title = tidy(line.custom_title),
            _ => {}
        }
        let Some(ts) = line.timestamp.and_then(|t| DateTime::parse_from_rfc3339(&t).ok()).map(|t| t.timestamp_millis()) else { return };
        project.first_active_ms = Some(project.first_active_ms.map_or(ts, |first| first.min(ts)));
        if ts < self.cutoff_ms {
            return;
        }
        session.stamps.insert(ts);
        let Some(Msg { id: Some(id), model: Some(model), usage: Some(usage) }) = line.message else { return };
        if line.kind == "assistant" && model != "<synthetic>" && self.weighed.insert((id, line.request_id), ts).is_none() {
            project.weights.push((ts, usage.weight()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use tempfile::TempDir;

    const T0: i64 = 1_797_814_923_000; // 2026-12-21T01:02:03Z
    const USAGE: &str = r#"{"input_tokens":3,"output_tokens":7,"cache_read_input_tokens":10,"cache_creation_input_tokens":99,"cache_creation":{"ephemeral_5m_input_tokens":4,"ephemeral_1h_input_tokens":6}}"#;
    const WEIGHT: f64 = 3.0 + 4.0 * 1.25 + 6.0 * 2.0 + 10.0 * 0.1 + 7.0 * 5.0;

    fn stamp(ms: i64) -> String {
        DateTime::from_timestamp_millis(ms).unwrap().to_rfc3339()
    }
    fn assistant(session: &str, id: &str, ms: i64) -> String {
        format!(
            r#"{{"message":{{"id":"{id}","model":"claude-opus-5-5","content":[{{"type":"text","text":"x"}}],"usage":{USAGE}}},"requestId":"r","type":"assistant","timestamp":"{}","cwd":"C:\\work\\App","sessionId":"{session}"}}"#,
            stamp(ms)
        ) + "\n"
    }
    fn user(session: &str, cwd: &str, ms: i64) -> String {
        format!(r#"{{"type":"user","message":{{"content":"hi"}},"timestamp":"{}","cwd":"{cwd}","sessionId":"{session}"}}"#, stamp(ms)) + "\n"
    }
    fn title(kind: &str, field: &str, session: &str, text: &str) -> String {
        format!(r#"{{"type":"{kind}","{field}":"{text}","sessionId":"{session}"}}"#) + "\n"
    }

    struct Logs {
        dir: TempDir,
        reader: LogReader,
    }
    impl Logs {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let reader = LogReader::new(dir.path().to_path_buf());
            Self { dir, reader }
        }
        fn append(&self, file: &str, text: impl AsRef<[u8]>) {
            let path = self.dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::OpenOptions::new().create(true).append(true).open(path).unwrap().write_all(text.as_ref()).unwrap();
        }
        fn replace(&self, file: &str, text: &str) {
            fs::write(self.dir.path().join(file), text).unwrap();
        }
        fn read(&mut self) -> &Projects {
            self.reader.refresh(0, |_| {});
            self.reader.projects()
        }
        fn stamps(&mut self, project: &str, session: &str) -> Vec<i64> {
            self.read()[project].sessions[session].stamps.iter().copied().collect()
        }
        fn weight(&self) -> f64 {
            self.reader.projects().values().flat_map(|p| &p.weights).map(|w| w.1).sum()
        }
    }

    #[test]
    fn work_lines_count_and_other_lines_do_not() {
        let mut l = Logs::new();
        l.append("p/s.jsonl", assistant("s", "m1", T0) + &user("s", "C:\\\\work\\\\App", T0 + 1));
        l.append("p/s.jsonl", format!("{{\"type\":\"call-started\",\"sessionId\":\"s\",\"timestamp\":\"{}\",\"input\":{{}}}}\n", stamp(T0 + 2)));
        l.append("p/s.jsonl", format!("{{\"type\":\"attachment\",\"sessionId\":\"s\",\"timestamp\":\"{}\",\"a\":{{\"type\":\"user\"}}}}\n", stamp(T0 + 3)));
        l.append("p/s.jsonl", b"{not json \"type\":\"user\"\n\xff\xfe\n");
        assert_eq!(l.stamps("p", "s"), [T0, T0 + 1, T0 + 2]);
        assert_eq!(l.weight(), WEIGHT);
        assert_eq!(l.reader.last_error, None);
    }

    #[test]
    fn cache_writes_without_a_breakdown_count_as_five_minute_writes() {
        let mut l = Logs::new();
        l.append("p/s.jsonl", assistant("s", "m1", T0).replace(USAGE, r#"{"input_tokens":1,"output_tokens":2,"cache_creation_input_tokens":40}"#));
        l.read();
        assert_eq!(l.weight(), 1.0 + 50.0 + 10.0);
    }

    #[test]
    fn synthetic_messages_have_no_weight() {
        let mut l = Logs::new();
        l.append("p/s.jsonl", assistant("s", "m1", T0).replace("claude-opus-5-5", "<synthetic>"));
        l.read();
        assert_eq!(l.weight(), 0.0);
    }

    #[test]
    fn copied_lines_double_neither_time_nor_weight() {
        let mut l = Logs::new();
        let line = assistant("s", "m1", T0);
        l.append("p/s.jsonl", line.clone() + &line);
        l.append("p/resumed.jsonl", &line);
        assert_eq!(l.stamps("p", "s"), [T0]);
        l.append("p/s.jsonl", &line);
        assert_eq!(l.stamps("p", "s"), [T0]);
        assert_eq!(l.weight(), WEIGHT);
    }

    #[test]
    fn subagent_files_count_for_their_parent_session_and_do_not_name_the_project() {
        let mut l = Logs::new();
        l.append("p/a/subagents/x.jsonl", user("s", "C:\\\\work\\\\App\\\\deep", T0));
        l.append("p/s.jsonl", user("s", "C:\\\\work\\\\App", T0 + 5));
        assert_eq!(l.stamps("p", "s"), [T0, T0 + 5]);
        assert_eq!(l.reader.projects()["p"].folder.as_deref(), Some("C:\\work\\App"));
    }

    #[test]
    fn last_generated_title_wins_and_a_rename_beats_it() {
        let mut l = Logs::new();
        l.append("p/s.jsonl", title("ai-title", "aiTitle", "s", "One") + &title("ai-title", "aiTitle", "s", " Two "));
        assert_eq!(l.read()["p"].sessions["s"].title(), Some("Two"));
        l.append("p/s.jsonl", title("custom-title", "customTitle", "s", "Mine") + &title("ai-title", "aiTitle", "s", "Three"));
        assert_eq!(l.read()["p"].sessions["s"].title(), Some("Mine"));
        l.append("p/s.jsonl", title("custom-title", "customTitle", "s", "  "));
        assert_eq!(l.read()["p"].sessions["s"].title(), Some("Three"));
    }

    #[test]
    fn partial_trailing_line_is_read_once_it_is_complete() {
        let mut l = Logs::new();
        let next = assistant("s", "m2", T0 + 9);
        let (a, b) = next.split_at(next.len() / 2);
        l.append("p/s.jsonl", assistant("s", "m1", T0) + a);
        assert_eq!(l.stamps("p", "s"), [T0]);
        l.append("p/s.jsonl", b);
        assert_eq!(l.stamps("p", "s"), [T0, T0 + 9]);
    }

    #[test]
    fn truncated_or_replaced_files_are_read_again() {
        let mut l = Logs::new();
        l.append("p/s.jsonl", assistant("s", "m1", T0) + &assistant("s", "m2", T0 + 1));
        l.read();
        l.replace("p/s.jsonl", &assistant("s", "m3", T0 + 2));
        assert_eq!(l.stamps("p", "s"), [T0 + 2]);
        l.replace("p/s.jsonl", &(4..8).map(|i| assistant("s", &format!("m{i}"), T0 + i)).collect::<String>());
        assert_eq!(l.stamps("p", "s"), [T0 + 4, T0 + 5, T0 + 6, T0 + 7]);
        assert_eq!(l.weight(), WEIGHT * 4.0);
    }

    #[test]
    fn old_times_are_dropped_but_the_first_activity_is_remembered() {
        let mut l = Logs::new();
        l.append("p/s.jsonl", assistant("s", "m1", T0) + &assistant("s", "m2", T0 + 100));
        l.reader.refresh(T0 + 50, |_| {});
        let p = &l.reader.projects()["p"];
        assert_eq!((p.first_active_ms, p.sessions["s"].stamps.len(), p.weights.len()), (Some(T0), 1, 1));
        l.reader.refresh(T0 + 200, |_| {});
        let p = &l.reader.projects()["p"];
        assert_eq!((p.first_active_ms, p.sessions["s"].stamps.len(), p.weights.len()), (Some(T0), 0, 0));
        // The clock was wrong and went back: everything is there again.
        assert_eq!(l.stamps("p", "s"), [T0, T0 + 100]);
        assert_eq!(l.weight(), WEIGHT * 2.0);
    }

    #[test]
    fn missing_folder_is_reported_not_an_error() {
        let mut r = LogReader::new(TempDir::new().unwrap().path().join("nope"));
        r.refresh(0, |_| {});
        assert!(!r.root_found && r.last_error.is_none() && r.projects().is_empty());
    }

    /// "My App" and "My-App" share one key, so a renamed folder keeps logging to the same place.
    #[test]
    fn a_renamed_folder_with_the_same_key_is_followed() {
        let mut l = Logs::new();
        l.append("C--w-My-App/a.jsonl", user("a", "C:\\\\w\\\\My App", T0) + &user("a", "C:\\\\w\\\\My App\\\\src", T0 + 1));
        assert_eq!(l.read()["C--w-My-App"].folder.as_deref(), Some("C:\\w\\My App"));
        l.append("C--w-My-App/b.jsonl", user("b", "C:\\\\w\\\\My-App", T0 + 2) + &user("b", "C:\\\\w\\\\My-App\\\\src", T0 + 3));
        assert_eq!(l.read()["C--w-My-App"].folder.as_deref(), Some("C:\\w\\My-App"));
    }
}
