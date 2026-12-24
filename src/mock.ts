/** In-browser backend for UI work and tests. `?limits=` picks a limit state, `?projects=N` a count, `?scan=` a scan state. */
import type { AgentEntry, AgentsSnapshot, MonitorState, Backend, CommandName, Commands, Connection, EventName, Events, LimitWindow, Limits, Project, Settings, ShortcutGroup, ShortcutItem, ShortcutKind, ShortcutSource, ShortcutsConfig, ShortcutsState, Snapshot, VaultReport } from "./contract";

const MIN = 60_000, HOUR = 60 * MIN, DAY = 24 * HOUR;
const SEED: readonly [string, string | null, number, number, number][] = [
  // name, latest title, minutes since active, active minutes over 7 days, share
  ["Startups or Builds", "Redesign the usage sidebar", 0, 612, 0.44],
  ["new-game-project", "Fix the jump physics on slopes", 34, 340, 0.22],
  ["Fork-Version-of-HomeDroid", null, 9 * 60, 188, 0.13],
  ["Eli-Character", "Rig the idle animation and check that every bone keeps its weight", 33 * 60, 151, 0.1],
  ["GodotStageDesign", "Lay out stage two", 4 * 24 * 60, 74, 0.05],
  ["Website", "Mobile menu", 5 * 24 * 60, 58, 0.04],
  ["Claude", "Notes", 6 * 24 * 60, 21, 0.02],
];

/** `?limits=` sets Claude. Gemini and GPT Astra come from T3 Code alone, so only "waiting" empties them. */
function limits(state: string, connection: Connection, now: number): Limits {
  const known = (usedPercent: number, inMs: number): LimitWindow => ({ kind: "known", usedPercent, resetsAtMs: now + inMs, capturedAtMs: now - 3 * MIN });
  const unknown = { kind: "unknown" } as const;
  const claude = (): [LimitWindow, LimitWindow] => {
    if (connection.kind !== "connected") return [unknown, unknown];
    switch (state) {
      case "waiting": return [unknown, unknown];
      case "warn": return [known(83.4, 48 * MIN), known(61, 2 * DAY)];
      case "danger": return [known(100, 12 * MIN), known(96.2, 5 * HOUR)];
      case "reset": return [{ kind: "reset", resetAtMs: now - 40 * MIN, capturedAtMs: now - 3 * HOUR }, known(41.2, 3 * DAY)];
      default: return [known(37.5, 2 * HOUR + 10 * MIN), known(41.2, 3 * DAY + 4 * HOUR)];
    }
  };
  const other = (used: number): LimitWindow => (state === "waiting" ? unknown : known(used, 3 * HOUR));
  const [fiveHour, sevenDay] = claude();
  return {
    connection,
    providers: [
      { id: "claude", name: "Claude", fiveHour, sevenDay },
      { id: "gemini", name: "Gemini", fiveHour: other(3.5), sevenDay: other(12) },
      { id: "codex", name: "GPT Astra", fiveHour: other(8), sevenDay: other(1) },
    ],
  };
}

// Mirrors default_groups() in src-tauri/src/shortcuts.rs.
const GROUPS: readonly ShortcutGroup[] = [
  { id: "games", name: "Games", icon: "games", custom: false },
  { id: "create", name: "Create & Media", icon: "create", custom: false },
  { id: "browsers", name: "Browsers & Study", icon: "browsers", custom: false },
  { id: "tools", name: "Tools", icon: "tools", custom: false },
  { id: "folders", name: "Folders", icon: "folders", custom: false },
  { id: "files", name: "Files & Docs", icon: "files", custom: false },
];

const SHORTCUTS: readonly [string, string, ShortcutKind, ShortcutSource, string][] = [
  // name, file name, kind, desktop it came from
  ["Visual Studio Code", "Visual Studio Code.lnk", "app", "desktop", "tools"],
  ["Google Chrome", "Google Chrome.lnk", "app", "publicDesktop", "browsers"],
  ["Godot Engine", "Godot Engine.lnk", "app", "desktop", "tools"],
  ["Steam", "Steam.lnk", "app", "publicDesktop", "games"],
  ["Startups or Builds", "Startups or Builds", "folder", "desktop", "folders"],
  ["School", "School", "folder", "desktop", "folders"],
  ["resume.pdf", "resume.pdf", "file", "desktop", "files"],
  ["ideas.txt", "ideas.txt", "file", "desktop", "files"],
];

const DESKTOPS = { desktop: "C:\\Users\\me\\Desktop", publicDesktop: "C:\\Users\\Public\\Desktop" } as const;
const VAULT = "C:\\Users\\me\\DesktopVault";

function mockShortcuts(config: ShortcutsConfig, vaulted: boolean): ShortcutsState {
  const items: ShortcutItem[] = SHORTCUTS.map(([name, file, kind, from, group], i) => {
    const id = `shortcut-${i}`;
    const originalPath = `${DESKTOPS[from as keyof typeof DESKTOPS]}\\${file}`;
    // The public desktop needs admin rights, so tidying leaves it alone.
    const inVault = vaulted && from === "desktop";
    return {
      id, name, kind, originalPath, path: inVault ? `${VAULT}\\${file}` : originalPath, source: inVault ? "vault" : from,
      groupId: config.overrides[id] ?? group, iconDataUrl: null, hidden: config.hiddenIds.includes(id),
    };
  });
  const own = new Map(config.groups.map((g) => [g.id, g]));
  const groups = [...GROUPS.map((g) => own.get(g.id) ?? g), ...config.groups.filter((g) => !GROUPS.some((d) => d.id === g.id))];
  const vaultCount = items.filter((s) => s.source === "vault").length;
  return { groups, items, vaultCount, desktopCount: items.length - vaultCount };
}

/** `?agents=` is "busy" (default), "input" or "idle". */
function mockAgents(state: string, now: number): AgentsSnapshot {
  const entry = (id: string, title: string, over: Partial<AgentEntry>): AgentEntry => ({
    id, title, provider: "Claude", model: "claude-sonnet-5-6", status: "working", detail: null, source: "t3",
    isSubagent: false, parentTitle: null, startedAtMs: now - 84_000, updatedAtMs: now - 2_000, ...over,
  });
  const active = state === "idle" ? [] : [
    entry("a", "Build the agent monitor", { status: state === "input" ? "needsInput" : "working", detail: state === "input" ? "Needs your answer" : "Running a command" }),
    entry("b", "Review the window code", { provider: "GPT Astra", model: "gpt-6.3-astra", isSubagent: true, parentTitle: "Build the agent monitor", detail: "Editing files" }),
    entry("c", "Plan the next release", { provider: "Gemini", model: "gemini-4-neon", status: "waiting", startedAtMs: now - 12 * MIN }),
  ];
  return {
    generatedAtMs: now,
    workingCount: active.filter((a) => a.status === "working").length,
    needsInputCount: active.filter((a) => a.status === "needsInput").length,
    active,
    recent: [
      entry("d", "Redesign the usage sidebar", { status: "completed", updatedAtMs: now - 2 * MIN }),
      entry("e", "Fix the jump physics", { provider: "Gemini", status: "failed", detail: "Run failed", updatedAtMs: now - HOUR }),
    ],
    t3Found: true,
  };
}

export function createMockBackend(): Backend {
  const q = new URLSearchParams(typeof location === "undefined" ? "" : location.search);
  const state = q.get("limits") ?? "normal";
  const count = Number(q.get("projects") ?? SEED.length);
  const scan = q.get("scan") ?? "done";
  let connection: Connection = state === "off" ? { kind: "notConnected" } : state === "other" ? { kind: "otherStatusLine" } : state === "unreadable" ? { kind: "unreadable", message: "settings.json is not valid JSON" } : { kind: "connected" };
  let settings: Settings = { alertsEnabled: true, startWithWindows: true, openOnHover: true, showAgentMonitor: true, monitorInBackground: false };
  let monitor: MonitorState = { x: null, y: null, collapsed: true, widthPx: null, heightPx: null };
  let config: ShortcutsConfig = { groups: [], overrides: {}, hiddenIds: [] };
  let vaulted = false;
  const listeners = new Map<EventName, Set<(p: never) => void>>();
  const emit = <E extends EventName>(name: E, payload: Events[E]): void => listeners.get(name)?.forEach((cb) => cb(payload as never));

  const snapshot = (): Snapshot => {
    const now = Date.now();
    const projects: Project[] = scan === "done" ? SEED.slice(0, count).map(([name, latestTitle, agoMin, activeMin, share], i) => {
      const today = agoMin < 10 * 60;
      return {
        projectKey: `C--work-${name}`, name, colorIndex: i, working: i === 0, lastActiveMs: now - agoMin * MIN, latestTitle, folderFound: i !== 4,
        today: today ? { activeMs: Math.round(activeMin / 3) * MIN, share: [0.6, 0.3, 0.1][i] ?? 0, sessions: 1 } : { activeMs: 0, share: 0, sessions: 0 },
        last7Days: { activeMs: activeMin * MIN, share, sessions: 1 + (i % 4) },
      };
    }) : [];
    const day = (back: number): string => { const d = new Date(now); d.setDate(d.getDate() - back); return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`; };
    return {
      generatedAtMs: now, limits: limits(state, connection, now), projects,
      days: [190, 0, 245, 80, 330, 412, 187].map((m, i) => ({ date: day(6 - i), activeMs: projects.length ? m * MIN : 0 })),
      scan: { complete: scan !== "running", logsDirFound: scan !== "nologs", files: 52, lastError: null },
    };
  };

  const moveVault = (to: boolean): VaultReport => {
    const before = mockShortcuts(config, vaulted).vaultCount;
    vaulted = to;
    const after = mockShortcuts(config, vaulted);
    emit("shortcuts-updated", null);
    const skipped = to ? after.items.filter((s) => s.source === "publicDesktop").map((s) => s.path) : [];
    return { moved: Math.abs(after.vaultCount - before), skipped };
  };

  const handlers: { [C in CommandName]: (a: Commands[C]["args"]) => Commands[C]["result"] } = {
    get_snapshot: snapshot,
    get_settings: () => settings,
    set_settings: ({ settings: s }) => { settings = s; emit("settings-changed", s); return s; },
    connect_usage: () => { connection = { kind: "connected" }; emit("usage-updated", { generatedAtMs: Date.now() }); return connection; },
    disconnect_usage: () => { connection = { kind: "notConnected" }; emit("usage-updated", { generatedAtMs: Date.now() }); return connection; },
    open_project: () => null,
    set_window_shape: () => null,
    set_shortcuts_window_shape: () => null,
    get_shortcuts: () => mockShortcuts(config, vaulted),
    launch_shortcut: () => null,
    open_shortcut_location: () => null,
    save_shortcuts_config: ({ config: c }) => { config = c; emit("shortcuts-updated", null); return mockShortcuts(config, vaulted); },
    tidy_desktop: () => moveVault(true),
    restore_desktop: () => moveVault(false),
    get_agents: () => mockAgents(q.get("agents") ?? "busy", Date.now()),
    set_monitor_size: () => null,
    save_monitor_state: ({ x, y, ...rest }) => { monitor = { ...rest, x: x ?? monitor.x, y: y ?? monitor.y }; return null; },
    get_monitor_state: () => monitor,
    start_monitor_drag: () => null,
    begin_monitor_resize: () => null,
    update_monitor_resize: () => null,
    end_monitor_resize: () => null,
  };
  return {
    kind: "mock",
    async call(name, args) { return (handlers[name] as (a: unknown) => never)(args); },
    async listen(name, cb) {
      const set = listeners.get(name) ?? new Set();
      set.add(cb as (p: never) => void); listeners.set(name, set);
      return () => { set.delete(cb as (p: never) => void); };
    },
  };
}
