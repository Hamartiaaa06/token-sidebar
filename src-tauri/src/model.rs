//! The data contract. Mirror of `src/contract.ts`; both are locked to `fixtures/contract.json`.
//!
//! Conventions: percentages are 0..100, shares are 0..1, timestamps are epoch ms,
//! JSON is camelCase, unknown keys are rejected, `None` always serializes as `null`.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const EVENT_USAGE_UPDATED: &str = "usage-updated";
pub const EVENT_SETTINGS_CHANGED: &str = "settings-changed";
pub const EVENT_OPEN_SETTINGS: &str = "open-settings";
pub const EVENT_SHOW_SIDEBAR: &str = "show-sidebar";
pub const EVENT_SHORTCUTS_UPDATED: &str = "shortcuts-updated";
pub const EVENT_AGENTS_UPDATED: &str = "agents-updated";

/// One subscription limit window, as last reported by T3 Code or Claude Code's status line.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum LimitWindow {
    /// Nothing reported yet. Never 0%.
    Unknown,
    Known { used_percent: f64, resets_at_ms: i64, captured_at_ms: i64 },
    /// The reported window has ended, so its percentage no longer applies.
    Reset { reset_at_ms: i64, captured_at_ms: i64 },
}

/// State of the `statusLine` entry in ~/.claude/settings.json.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Connection {
    NotConnected,
    Connected,
    /// The user has a different status line. It is never replaced.
    OtherStatusLine,
    Unreadable { message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderId {
    Claude,
    Gemini,
    Codex,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderLimits {
    pub id: ProviderId,
    pub name: String,
    pub five_hour: LimitWindow,
    pub seven_day: LimitWindow,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Limits {
    /// Claude Code's status line, the second source for Claude's limits.
    pub connection: Connection,
    /// Always Claude, Gemini, GPT Astra, in that order.
    pub providers: Vec<ProviderLimits>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Activity {
    /// Estimated: gaps between log entries, ignoring gaps over 10 minutes.
    pub active_ms: i64,
    /// Estimated share of Claude Code work across all projects in the same period, 0..1.
    pub share: f64,
    pub sessions: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Project {
    /// First directory level under ~/.claude/projects.
    pub project_key: String,
    pub name: String,
    pub color_index: u32,
    /// A live Claude Code session in this project is busy right now.
    pub working: bool,
    pub last_active_ms: i64,
    /// Title of the most recently active session, if it has one.
    pub latest_title: Option<String>,
    pub folder_found: bool,
    pub today: Activity,
    pub last7_days: Activity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Day {
    /// Local "YYYY-MM-DD".
    pub date: String,
    pub active_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScanInfo {
    /// False until the first full scan finishes.
    pub complete: bool,
    pub logs_dir_found: bool,
    pub files: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    pub generated_at_ms: i64,
    pub limits: Limits,
    /// Active in the last 7 local days (today included). Working first, then most recent.
    pub projects: Vec<Project>,
    /// Exactly 7 local days, oldest first, today last. Sum of all projects' active time.
    pub days: Vec<Day>,
    pub scan: ScanInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    /// One Windows notification when a limit reaches 80%.
    pub alerts_enabled: bool,
    pub start_with_windows: bool,
    /// Hovering a side tab opens its sidebar. Off: a click does.
    pub open_on_hover: bool,
    /// Show the agent monitor window.
    pub show_agent_monitor: bool,
    pub monitor_in_background: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { alerts_enabled: true, start_with_windows: false, open_on_hover: true, show_agent_monitor: true, monitor_in_background: false }
    }
}

/// Logical px, relative to the window's top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolidRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Logical px.
/// `solid` is the clip region: only these parts are drawn and catch clicks. While a morph runs it may be a larger cover.
/// Empty means the whole window.
/// `hit` lists the parts that count as "pointer inside": always the target shape, never the cover. Empty means same as `solid`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WindowShape {
    pub solid: Vec<SolidRect>,
    pub hit: Vec<SolidRect>,
    pub width_px: u32,
    pub height_px: u32,
    pub top_px: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShortcutKind {
    App,
    Folder,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShortcutSource {
    Desktop,
    PublicDesktop,
    /// Moved off the desktop by `tidy_desktop`.
    Vault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortcutItem {
    pub id: String,
    pub name: String,
    /// Where the file is now.
    pub path: String,
    /// Where it was found on the desktop.
    pub original_path: String,
    pub kind: ShortcutKind,
    pub source: ShortcutSource,
    pub group_id: String,
    pub icon_data_url: Option<String>,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortcutGroup {
    pub id: String,
    pub name: String,
    pub icon: String,
    /// Made by the user.
    pub custom: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortcutsState {
    pub groups: Vec<ShortcutGroup>,
    pub items: Vec<ShortcutItem>,
    pub vault_count: u32,
    pub desktop_count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortcutsConfig {
    pub groups: Vec<ShortcutGroup>,
    /// Item id to group id.
    pub overrides: BTreeMap<String, String>,
    pub hidden_ids: Vec<String>,
}

/// Result of moving files into or out of the vault.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VaultReport {
    pub moved: u32,
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentStatus {
    Working,
    Waiting,
    NeedsInput,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentSource {
    #[serde(rename = "t3")]
    T3,
    #[serde(rename = "claudeCli")]
    ClaudeCli,
    #[serde(rename = "codexCli")]
    CodexCli,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentEntry {
    pub id: String,
    pub title: String,
    /// "Claude", "Gemini", "GPT Astra" or "CLI".
    pub provider: String,
    pub model: Option<String>,
    pub status: AgentStatus,
    /// Current activity, or why it stopped.
    pub detail: Option<String>,
    pub source: AgentSource,
    pub is_subagent: bool,
    pub parent_title: Option<String>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentsSnapshot {
    pub generated_at_ms: i64,
    pub working_count: u32,
    pub needs_input_count: u32,
    /// Working, waiting or needing input. Subagents follow their parent.
    pub active: Vec<AgentEntry>,
    /// Finished, failed or cancelled, newest first.
    pub recent: Vec<AgentEntry>,
    pub t3_found: bool,
}

/// Logical px.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MonitorSize {
    pub width_px: u32,
    pub height_px: u32,
}

/// Where the monitor window was left. `x` and `y` are physical screen px of its top left.
/// `width_px` and `height_px` are the card size the user chose, in logical px. Both null means fit the content.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MonitorState {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub collapsed: bool,
    #[serde(default)]
    pub width_px: Option<u32>,
    #[serde(default)]
    pub height_px: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde_json::Value;

    const FIXTURE: &str = include_str!("../../fixtures/contract.json");

    /// Parse the fixture section into `T` and serialize back: it must be identical,
    /// so field names, nulls, tags and number shapes match the TypeScript side.
    fn roundtrip<T: DeserializeOwned + Serialize>(section: &Value) {
        let typed: T = serde_json::from_value(section.clone()).expect("fixture parses into Rust type");
        assert_eq!(&serde_json::to_value(&typed).unwrap(), section);
    }

    #[test]
    fn fixture_roundtrips() {
        let fx: Value = serde_json::from_str(FIXTURE).unwrap();
        let mut keys: Vec<_> = fx.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["agentsSnapshot", "connections", "limitWindows", "monitorState", "settings", "shortcutsConfig", "shortcutsState", "snapshot", "vaultReport", "windowShape"]
        );
        roundtrip::<Snapshot>(&fx["snapshot"]);
        roundtrip::<Vec<LimitWindow>>(&fx["limitWindows"]);
        roundtrip::<Vec<Connection>>(&fx["connections"]);
        roundtrip::<Settings>(&fx["settings"]);
        roundtrip::<AgentsSnapshot>(&fx["agentsSnapshot"]);
        roundtrip::<MonitorState>(&fx["monitorState"]);
        roundtrip::<WindowShape>(&fx["windowShape"]);
        roundtrip::<ShortcutsState>(&fx["shortcutsState"]);
        roundtrip::<ShortcutsConfig>(&fx["shortcutsConfig"]);
        roundtrip::<VaultReport>(&fx["vaultReport"]);
    }

    #[test]
    fn unknown_keys_rejected() {
        let bad = r#"{"alertsEnabled":true,"startWithWindows":false,"openOnHover":true,"showAgentMonitor":true,"extra":1}"#;
        assert!(serde_json::from_str::<Settings>(bad).is_err());
    }
}
