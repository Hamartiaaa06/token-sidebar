/**
 * The data contract between the Rust backend and the UI.
 * Mirror of src-tauri/src/model.rs. Both sides are locked to fixtures/contract.json.
 *
 * Conventions
 * - No money anywhere. Percentages are 0..100 (`usedPercent`), shares are 0..1.
 * - Timestamps are epoch milliseconds (`...Ms`). Calendar days are local "YYYY-MM-DD".
 * - Everything is camelCase. Unknown keys are rejected.
 */
import { z } from "zod";

// The CSP blocks eval, which zod would otherwise probe for.
z.config({ jitless: true });

const int = z.number().int();
const nonNeg = int.nonnegative();

// ---------- usage limits ----------
/** One subscription limit window, as last reported by T3 Code or Claude Code's status line. */
export const LimitWindowSchema = z.discriminatedUnion("kind", [
  /** Nothing reported yet. Never shown as 0%. */
  z.strictObject({ kind: z.literal("unknown") }),
  z.strictObject({ kind: z.literal("known"), usedPercent: z.number().finite().nonnegative(), resetsAtMs: int, capturedAtMs: int }),
  /** The reported window has ended, so its percentage no longer applies. */
  z.strictObject({ kind: z.literal("reset"), resetAtMs: int, capturedAtMs: int }),
]);
export type LimitWindow = z.infer<typeof LimitWindowSchema>;

/** State of the `statusLine` entry in ~/.claude/settings.json. */
export const ConnectionSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("notConnected") }),
  z.strictObject({ kind: z.literal("connected") }),
  /** The user has a different status line. We never replace it. */
  z.strictObject({ kind: z.literal("otherStatusLine") }),
  z.strictObject({ kind: z.literal("unreadable"), message: z.string() }),
]);
export type Connection = z.infer<typeof ConnectionSchema>;

export const ProviderIdSchema = z.enum(["claude", "gemini", "codex"]);
export type ProviderId = z.infer<typeof ProviderIdSchema>;

export const ProviderLimitsSchema = z.strictObject({ id: ProviderIdSchema, name: z.string().min(1), fiveHour: LimitWindowSchema, sevenDay: LimitWindowSchema });
export type ProviderLimits = z.infer<typeof ProviderLimitsSchema>;

export const LimitsSchema = z.strictObject({
  /** Claude Code's status line, the second source for Claude's limits. */
  connection: ConnectionSchema,
  /** Always Claude, Gemini, GPT Astra, in that order. */
  providers: z.array(ProviderLimitsSchema).length(3),
});
export type Limits = z.infer<typeof LimitsSchema>;

// ---------- projects ----------
export const ActivitySchema = z.strictObject({
  /** Estimated: gaps between log entries, ignoring gaps over 10 minutes. */
  activeMs: nonNeg,
  /** Estimated share of Claude Code work across all projects in the same period, 0..1. */
  share: z.number().min(0).max(1),
  sessions: nonNeg,
});
export type Activity = z.infer<typeof ActivitySchema>;

export const ProjectSchema = z.strictObject({
  /** First directory level under ~/.claude/projects. */
  projectKey: z.string().min(1),
  name: z.string().min(1),
  colorIndex: nonNeg,
  /** A live Claude Code session in this project is busy right now. */
  working: z.boolean(),
  lastActiveMs: int,
  /** Title of the most recently active session. null when it has none. */
  latestTitle: z.string().nullable(),
  /** The project folder still exists, so it can be opened. */
  folderFound: z.boolean(),
  today: ActivitySchema,
  last7Days: ActivitySchema,
});
export type Project = z.infer<typeof ProjectSchema>;

export const DaySchema = z.strictObject({ date: z.string().regex(/^\d{4}-\d{2}-\d{2}$/), activeMs: nonNeg });
export type Day = z.infer<typeof DaySchema>;

export const ScanInfoSchema = z.strictObject({
  /** False until the first full scan finishes. */
  complete: z.boolean(),
  logsDirFound: z.boolean(),
  files: nonNeg,
  lastError: z.string().nullable(),
});
export type ScanInfo = z.infer<typeof ScanInfoSchema>;

export const SnapshotSchema = z.strictObject({
  generatedAtMs: int,
  limits: LimitsSchema,
  /** Active in the last 7 local days (today included). Working first, then most recent. */
  projects: z.array(ProjectSchema),
  /** Exactly 7 local days, oldest first, today last. Sum of all projects' active time. */
  days: z.array(DaySchema).length(7),
  scan: ScanInfoSchema,
});
export type Snapshot = z.infer<typeof SnapshotSchema>;

// ---------- settings ----------
export const SettingsSchema = z.strictObject({
  /** One Windows notification when a limit reaches 80%. */
  alertsEnabled: z.boolean(),
  startWithWindows: z.boolean(),
  /** Hovering a side tab opens its sidebar. Off: a click does. */
  openOnHover: z.boolean(),
  /** Show the agent monitor window. */
  showAgentMonitor: z.boolean(),
  monitorInBackground: z.boolean(),
});
export type Settings = z.infer<typeof SettingsSchema>;

// ---------- window ----------
/** Logical px, relative to the window's top left. */
export const SolidRectSchema = z.strictObject({ x: int, y: int, w: int.positive(), h: int.positive() });
export type SolidRect = z.infer<typeof SolidRectSchema>;

/**
 * Logical px. The OS window must equal the visible shape. topPx is the top edge inside the primary work area.
 * solid: the clip region. During a morph it can be larger than the shape. Empty means the whole window.
 * hit: the parts that count as "pointer inside". Always the target shape, never the cover. Empty means the same as solid.
 */
export const WindowShapeSchema = z.strictObject({
  solid: z.array(SolidRectSchema),
  hit: z.array(SolidRectSchema),
  widthPx: int.positive(),
  heightPx: int.positive(),
  topPx: nonNeg,
});
export type WindowShape = z.infer<typeof WindowShapeSchema>;

// ---------- shortcuts ----------
export const ShortcutKindSchema = z.enum(["app", "folder", "file"]);
export type ShortcutKind = z.infer<typeof ShortcutKindSchema>;

/** "vault": moved off the desktop by tidy_desktop. */
export const ShortcutSourceSchema = z.enum(["desktop", "publicDesktop", "vault"]);
export type ShortcutSource = z.infer<typeof ShortcutSourceSchema>;

export const ShortcutItemSchema = z.strictObject({
  id: z.string(),
  name: z.string(),
  /** Where the file is now. */
  path: z.string(),
  /** Where it was found on the desktop. */
  originalPath: z.string(),
  kind: ShortcutKindSchema,
  source: ShortcutSourceSchema,
  groupId: z.string(),
  iconDataUrl: z.string().nullable(),
  hidden: z.boolean(),
});
export type ShortcutItem = z.infer<typeof ShortcutItemSchema>;

export const ShortcutGroupSchema = z.strictObject({
  id: z.string(),
  name: z.string(),
  icon: z.string(),
  /** Made by the user. */
  custom: z.boolean(),
});
export type ShortcutGroup = z.infer<typeof ShortcutGroupSchema>;

export const ShortcutsStateSchema = z.strictObject({
  groups: z.array(ShortcutGroupSchema),
  items: z.array(ShortcutItemSchema),
  vaultCount: nonNeg,
  desktopCount: nonNeg,
});
export type ShortcutsState = z.infer<typeof ShortcutsStateSchema>;

export const ShortcutsConfigSchema = z.strictObject({
  groups: z.array(ShortcutGroupSchema),
  /** Item id to group id. */
  overrides: z.record(z.string(), z.string()),
  hiddenIds: z.array(z.string()),
});
export type ShortcutsConfig = z.infer<typeof ShortcutsConfigSchema>;

/** Result of moving files into or out of the vault. */
export const VaultReportSchema = z.strictObject({ moved: nonNeg, skipped: z.array(z.string()) });
export type VaultReport = z.infer<typeof VaultReportSchema>;

// ---------- agent monitor ----------
export const AgentStatusSchema = z.enum(["working", "waiting", "needsInput", "completed", "failed", "cancelled"]);
export type AgentStatus = z.infer<typeof AgentStatusSchema>;

export const AgentSourceSchema = z.enum(["t3", "claudeCli", "codexCli"]);
export type AgentSource = z.infer<typeof AgentSourceSchema>;

export const AgentProviderSchema = z.enum(["Claude", "Gemini", "GPT Astra", "CLI"]);
export type AgentProvider = z.infer<typeof AgentProviderSchema>;

export const AgentEntrySchema = z.strictObject({
  id: z.string().min(1),
  title: z.string(),
  provider: AgentProviderSchema,
  model: z.string().nullable(),
  status: AgentStatusSchema,
  /** Current activity, or why it stopped. */
  detail: z.string().nullable(),
  source: AgentSourceSchema,
  isSubagent: z.boolean(),
  parentTitle: z.string().nullable(),
  startedAtMs: int,
  updatedAtMs: int,
});
export type AgentEntry = z.infer<typeof AgentEntrySchema>;

export const AgentsSnapshotSchema = z.strictObject({
  generatedAtMs: int,
  workingCount: nonNeg,
  needsInputCount: nonNeg,
  /** Working, waiting or needing input. Subagents follow their parent. */
  active: z.array(AgentEntrySchema),
  /** Finished, failed or cancelled, newest first. */
  recent: z.array(AgentEntrySchema),
  t3Found: z.boolean(),
});
export type AgentsSnapshot = z.infer<typeof AgentsSnapshotSchema>;

/** Logical px. */
export const MonitorSizeSchema = z.strictObject({ widthPx: int.positive(), heightPx: int.positive() });
export type MonitorSize = z.infer<typeof MonitorSizeSchema>;

/**
 * Where the monitor window was left. x and y are physical screen px of its top left.
 * widthPx and heightPx are the card size the user chose, in logical px. Both null means fit the content.
 */
export const MonitorStateSchema = z.strictObject({
  x: int.nullable(),
  y: int.nullable(),
  collapsed: z.boolean(),
  widthPx: int.positive().nullable(),
  heightPx: int.positive().nullable(),
});
export type MonitorState = z.infer<typeof MonitorStateSchema>;

/** The edge or corner of the monitor card being dragged. */
export type ResizeEdge = "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw";

// ---------- commands and events ----------
type None = Record<string, never>;
/** Tauri command names (Rust fn names) and their argument/return types. All reject with a message string. */
export interface Commands {
  get_snapshot: { args: None; result: Snapshot };
  get_settings: { args: None; result: Settings };
  /** Persists, emits settings-changed, returns the stored value. */
  set_settings: { args: { settings: Settings }; result: Settings };
  /** Adds our entry to ~/.claude/settings.json after backing the file up. Never replaces another status line. */
  connect_usage: { args: None; result: Connection };
  /** Removes only our own entry. */
  disconnect_usage: { args: None; result: Connection };
  /** Opens the project's folder in File Explorer. */
  open_project: { args: { projectKey: string }; result: null };
  set_window_shape: { args: { shape: WindowShape }; result: null };
  set_shortcuts_window_shape: { args: { shape: WindowShape }; result: null };
  get_shortcuts: { args: None; result: ShortcutsState };
  launch_shortcut: { args: { path: string }; result: null };
  open_shortcut_location: { args: { path: string }; result: null };
  /** Persists, returns the resulting state. */
  save_shortcuts_config: { args: { config: ShortcutsConfig }; result: ShortcutsState };
  /** Moves desktop items into the vault. */
  tidy_desktop: { args: None; result: VaultReport };
  /** Moves vault items back to the desktop. */
  restore_desktop: { args: None; result: VaultReport };
  get_agents: { args: None; result: AgentsSnapshot };
  /** Resizes the monitor window, keeping the corner nearest the screen's corner in place. */
  set_monitor_size: { args: { widthPx: number; heightPx: number }; result: null };
  /** null x or y keeps the stored position, which the backend tracks while the window is dragged. A null size is stored as is. */
  save_monitor_state: { args: MonitorState; result: null };
  get_monitor_state: { args: None; result: MonitorState };
  /** Call while the primary button is down. */
  start_monitor_drag: { args: None; result: null };
  /** Call while the primary button is down. The backend follows the pointer and keeps the opposite edge fixed. */
  begin_monitor_resize: { args: { edge: ResizeEdge }; result: null };
  update_monitor_resize: { args: None; result: null };
  /** The new size, or null if the press never became a drag. */
  end_monitor_resize: { args: None; result: MonitorSize | null };
}
export type CommandName = keyof Commands;

/** Events the backend emits. The UI re-fetches via the commands above. */
export interface Events {
  "usage-updated": { generatedAtMs: number };
  "settings-changed": Settings;
  "open-settings": null; // tray menu "Settings"
  "show-sidebar": null; // tray menu "Show"
  "shortcuts-updated": null;
  "agents-updated": null;
}
export type EventName = keyof Events;

/** The one interface the UI talks to. Implemented by the tauri backend and by src/mock.ts. */
export interface Backend {
  readonly kind: "tauri" | "mock";
  call<C extends CommandName>(name: C, args: Commands[C]["args"]): Promise<Commands[C]["result"]>;
  listen<E extends EventName>(name: E, cb: (payload: Events[E]) => void): Promise<() => void>;
}

export const fixtureSchemas = {
  snapshot: SnapshotSchema,
  limitWindows: z.array(LimitWindowSchema),
  connections: z.array(ConnectionSchema),
  settings: SettingsSchema,
  windowShape: WindowShapeSchema,
  shortcutsState: ShortcutsStateSchema,
  shortcutsConfig: ShortcutsConfigSchema,
  vaultReport: VaultReportSchema,
  agentsSnapshot: AgentsSnapshotSchema,
  monitorState: MonitorStateSchema,
};

/** Runtime parsers for command results (used at the Tauri boundary and by tests). */
export const commandResultSchemas: { [C in CommandName]: z.ZodType<Commands[C]["result"]> } = {
  get_snapshot: SnapshotSchema,
  get_settings: SettingsSchema,
  set_settings: SettingsSchema,
  connect_usage: ConnectionSchema,
  disconnect_usage: ConnectionSchema,
  open_project: z.null(),
  set_window_shape: z.null(),
  set_shortcuts_window_shape: z.null(),
  get_shortcuts: ShortcutsStateSchema,
  launch_shortcut: z.null(),
  open_shortcut_location: z.null(),
  save_shortcuts_config: ShortcutsStateSchema,
  tidy_desktop: VaultReportSchema,
  restore_desktop: VaultReportSchema,
  get_agents: AgentsSnapshotSchema,
  set_monitor_size: z.null(),
  save_monitor_state: z.null(),
  get_monitor_state: MonitorStateSchema,
  start_monitor_drag: z.null(),
  begin_monitor_resize: z.null(),
  update_monitor_resize: z.null(),
  end_monitor_resize: MonitorSizeSchema.nullable(),
};
