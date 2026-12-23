/**
 * Pure sidebar model: what the strip shows (view models), how the UI moves between shapes
 * (one reducer), and how big the visible shape is (layout). No DOM here, so it is unit tested.
 */
import type { Connection, LimitWindow, ProviderId, Project, Snapshot, SolidRect } from "../contract";
import { activeText, agoText, clockText, durationText, levelOf, percentText, providerLimits, PROVIDERS, worstLevel, type Level } from "../usage";

// ---------- geometry, logical px ----------
export const G = {
  /** Radius of the concave fillets where the shape meets the screen edge. */
  flare: 20,
  collapsedW: 32,
  collapsedH: 52,
  stripW: 80,
  cardW: 258,
  padTop: 12,
  padBottom: 8,
  usageSlot: 76,
  usageCenterY: 25,
  dividerH: 5,
  projectSlot: 52,
  statusH: 92,
  moreH: 30,
  gearD: 42,
  gearGap: 8,
  gearTail: 4,
  /** The body grows into the settings panel; the panel content sits on top of it. */
  settingsW: 440,
  settingsH: 600,
  /** Radius of the fillets between card and strip (--sb-fr). */
  cardFillet: 16,
  /** Below this gap a card's fillet would hit the strip's rounded corner, so the card lines up with the strip's end instead. */
  joinGap: 38,
  /** Extra window room while the spring overshoots. */
  slack: 28,
} as const;

export const MAX_PROJECTS = 6;
export const STATUS_KEY = "status";

// ---------- view models ----------
export type CardVM =
  | { readonly kind: "usage"; readonly title: string; readonly limits: readonly [LimitRow, LimitRow]; readonly updated: string }
  | { readonly kind: "message"; readonly title: string; readonly text: string; readonly canPin: boolean; readonly button: SettingsButton }
  | {
      readonly kind: "project"; readonly title: string; readonly projectKey: string; readonly working: boolean; readonly activity: string;
      readonly latestTitle: string | null; readonly stats: readonly [active: string, share: string, sessions: string]; readonly folderFound: boolean;
    };

/** Label of the message card's button, which opens settings. */
export type SettingsButton = "Open settings" | "Connect…" | null;

export interface LimitRow {
  readonly label: string;
  /** "37%", "Reset" or "–". */
  readonly value: string;
  readonly level: Level;
  readonly fill: number;
  readonly note: string;
}

/** One provider's ring. It shows the 5-hour limit, coloured by the worse of both limits. */
export interface UsageVM {
  readonly key: string;
  readonly name: string;
  readonly state: LimitWindow["kind"];
  readonly level: Level;
  /** 0..100, how much of the ring is filled. */
  readonly fill: number;
  readonly center: string;
  readonly aria: string;
  readonly card: CardVM;
}
export interface ProjectVM {
  readonly key: string;
  readonly initials: string;
  readonly color: number;
  readonly fill: number;
  readonly working: boolean;
  readonly aria: string;
  readonly card: CardVM;
}
export type StatusState = "scanning" | "noLogs" | "noProjects" | "error";
export type Area =
  | { readonly tag: "projects"; readonly shown: readonly ProjectVM[]; readonly hidden: number }
  | { readonly tag: "status"; readonly state: StatusState; readonly text: string; readonly card: CardVM };

export interface Content {
  readonly usage: readonly UsageVM[];
  readonly area: Area;
  /** The worst limit of any provider, for the collapsed tab. */
  readonly alert: Level;
}

export function initials(name: string): string {
  const parts = name.split(/[^\p{L}\p{N}]+/u).filter(Boolean).map((p) => [...p]);
  const [first, second] = parts;
  if (!first) return "?";
  return ((first[0] ?? "") + (second ? (second[0] ?? "") : (first[1] ?? ""))).toUpperCase();
}

/** A reset can pass between two backend updates. The old percentage stops applying at that moment. */
export function currentWindow(w: LimitWindow, nowMs: number): LimitWindow {
  return w.kind === "known" && w.resetsAtMs <= nowMs ? { kind: "reset", resetAtMs: w.resetsAtMs, capturedAtMs: w.capturedAtMs } : w;
}

function unknownText(id: ProviderId, c: Connection | null): { text: string; button: SettingsButton } {
  if (c !== null && id !== "claude") return { text: "Waiting for T3 Code to report usage.", button: null };
  switch (c?.kind) {
    case undefined: return { text: "Loading your usage.", button: null };
    case "connected": return { text: "Waiting for Claude Code's next reply.", button: null };
    case "notConnected": return { text: "Not connected. Open settings to connect.", button: "Connect…" };
    case "otherStatusLine": return { text: "Claude Code already uses another status line. Open settings for details.", button: "Open settings" };
    case "unreadable": return { text: "Claude Code's settings file can't be read. Open settings for details.", button: "Open settings" };
  }
}

function limitRow(label: string, w: LimitWindow, nowMs: number): LimitRow {
  const row = { label, level: levelOf(w), fill: 0 };
  switch (w.kind) {
    case "unknown": return { ...row, value: "–", note: "Not reported yet." };
    case "reset": return { ...row, value: "Reset", note: `Reset at ${clockText(w.resetAtMs, nowMs)}` };
    case "known": {
      const today = new Date(w.resetsAtMs).toDateString() === new Date(nowMs).toDateString();
      const note = `Resets in ${durationText(w.resetsAtMs - nowMs)}, ${today ? "at " : ""}${clockText(w.resetsAtMs, nowMs)}`;
      return { ...row, value: percentText(w.usedPercent), fill: Math.min(100, w.usedPercent), note };
    }
  }
}

function usageVM({ id, name, short }: (typeof PROVIDERS)[number], snap: Snapshot | null, nowMs: number): UsageVM {
  const limits = providerLimits(snap, id);
  const five = currentWindow(limits.fiveHour, nowMs), week = currentWindow(limits.sevenDay, nowMs);
  const rows = [limitRow("5-hour session", five, nowMs), limitRow("Weekly", week, nowMs)] as const;
  const level = worstLevel([rows[0].level, rows[1].level]);
  const base = { key: `provider:${id}`, name: short, state: five.kind, level, fill: rows[0].fill, center: rows[0].value };
  const captured = [five, week].flatMap((w) => (w.kind === "unknown" ? [] : [w.capturedAtMs]));
  if (captured.length === 0) {
    const { text, button } = unknownText(id, snap?.limits.connection ?? null);
    return { ...base, aria: `${name}: unknown. ${text}`, card: { kind: "message", title: name, text, canPin: true, button } };
  }
  const updated = `Updated ${agoText(Math.max(...captured), nowMs)}`;
  const spoken = rows.map((r) => `${r.label}: ${r.value === "–" ? "unknown" : r.value.endsWith("%") ? `${r.value} used. ${r.note}` : r.note}`).join(". ").replaceAll("..", ".");
  return { ...base, aria: `${name}. ${spoken}. ${updated}.`, card: { kind: "usage", title: name, limits: rows, updated } };
}

const projectKeyOf = (p: Project): string => `project:${p.projectKey}`;
function projectVM(p: Project, nowMs: number): ProjectVM {
  const { activeMs, share, sessions } = p.last7Days;
  const activity = p.working ? "Working now" : `Active ${agoText(p.lastActiveMs, nowMs)}`;
  const shareText = share > 0 && share < 0.01 ? "<1%" : `${Math.round(share * 100)}%`;
  const latest = p.latestTitle === null ? "" : ` Latest session: ${p.latestTitle}.`;
  return {
    key: projectKeyOf(p),
    initials: initials(p.name),
    color: p.colorIndex % 8,
    fill: share * 100,
    working: p.working,
    aria: `${p.name}. ${activity}.${latest} Last 7 days, estimated: ${activeText(activeMs)} active, ${shareText} of your activity. ${sessions} ${sessions === 1 ? "session" : "sessions"}.`,
    card: { kind: "project", title: p.name, projectKey: p.projectKey, working: p.working, activity, latestTitle: p.latestTitle, stats: [activeText(activeMs), shareText, String(sessions)], folderFound: p.folderFound },
  };
}

const statusArea = (state: StatusState, text: string, title: string, detail: string): Area =>
  ({ tag: "status", state, text, card: { kind: "message", title, text: detail, canPin: false, button: null } });

function areaOf(snap: Snapshot | null, error: string | null, nowMs: number, maxBodyH: number, pinned: string | null): Area {
  if (snap === null) {
    return error === null
      ? statusArea("scanning", "Loading", "Loading", "Reading your Claude Code activity.")
      : statusArea("error", "Can't load", "Can't load your activity", error);
  }
  if (!snap.scan.logsDirFound) return statusArea("noLogs", "No activity yet", "No activity yet", "No Claude Code logs found. Projects appear after you use Claude Code.");
  if (snap.projects.length === 0) {
    return snap.scan.complete
      ? statusArea("noProjects", "No recent projects", "No recent projects", "Projects you work on in Claude Code appear here for 7 days.")
      : statusArea("scanning", "Scanning", "Finding your projects", "Reading Claude Code logs. The first scan can take a minute.");
  }
  const total = snap.projects.length;
  let n = Math.min(MAX_PROJECTS, total);
  while (n > 0 && projectsBodyH(n, total - n) > maxBodyH) n--;
  // A pinned project keeps the last place when newer ones would push it out.
  const at = snap.projects.findIndex((p) => projectKeyOf(p) === pinned);
  const pushedOut = n > 0 && at >= n ? snap.projects[at] : undefined;
  const shown = pushedOut ? [...snap.projects.slice(0, n - 1), pushedOut] : snap.projects.slice(0, n);
  return { tag: "projects", shown: shown.map((p) => projectVM(p, nowMs)), hidden: total - n };
}

export function buildContent(snap: Snapshot | null, error: string | null, nowMs: number, maxBodyH: number, pinned: string | null = null): Content {
  const usage = PROVIDERS.map((p) => usageVM(p, snap, nowMs));
  return { usage, area: areaOf(snap, error, nowMs, maxBodyH, pinned), alert: worstLevel(usage.map((u) => u.level)) };
}

/** Every hoverable part of the strip: its card and the y of its middle inside the body. */
export interface Target { readonly key: string; readonly card: CardVM; readonly centerY: number }
export function targets(c: Content): readonly Target[] {
  const usage = c.usage.map((u, i) => ({ key: u.key, card: u.card, centerY: G.padTop + i * G.usageSlot + G.usageCenterY }));
  const top = usageBlockH;
  const area = c.area.tag === "status"
    ? [{ key: STATUS_KEY, card: c.area.card, centerY: top + G.statusH / 2 }]
    : c.area.shown.map((p, i) => ({ key: p.key, card: p.card, centerY: top + (i + 0.5) * G.projectSlot }));
  return [...usage, ...area];
}

// ---------- state machine ----------
export type Shell = "collapsed" | "strip" | "settings";
export interface UiState {
  readonly shell: Shell;
  /** Pointer or focus is inside the sidebar. */
  readonly inside: boolean;
  readonly hover: string | null;
  readonly pinned: string | null;
}
export const initialUi: UiState = { shell: "collapsed", inside: false, hover: null, pinned: null };

export type UiEvent =
  | { readonly t: "enter" }
  | { readonly t: "leave" }
  | { readonly t: "ringEnter"; readonly key: string }
  | { readonly t: "ringLeave"; readonly key: string }
  | { readonly t: "pin"; readonly key: string }
  /** New data: these are the keys that still exist. */
  | { readonly t: "keys"; readonly keys: readonly string[] }
  | { readonly t: "settings"; readonly open: boolean }
  | { readonly t: "escape" }
  | { readonly t: "show" };

const rest = (s: UiState): UiState => ({ ...s, shell: s.shell === "settings" ? "settings" : s.inside || s.pinned !== null ? "strip" : "collapsed" });

export function reduce(s: UiState, e: UiEvent): UiState {
  switch (e.t) {
    case "enter":
    case "show":
      return rest({ ...s, inside: true });
    case "leave":
      return rest({ ...s, inside: false, hover: null });
    case "ringEnter":
      return rest({ ...s, inside: true, hover: e.key });
    case "ringLeave":
      return s.hover === e.key ? { ...s, hover: null } : s;
    case "pin":
      return rest({ ...s, pinned: s.pinned === e.key ? null : e.key });
    case "keys": {
      const keep = (k: string | null): string | null => (k !== null && e.keys.includes(k) ? k : null);
      const hover = keep(s.hover), pinned = keep(s.pinned);
      return hover === s.hover && pinned === s.pinned ? s : rest({ ...s, hover, pinned });
    }
    case "settings":
      return e.open ? { ...s, shell: "settings", hover: null } : rest({ ...s, shell: "collapsed" });
    case "escape":
      return rest({ ...s, pinned: null, hover: null, inside: false });
  }
}

/** The part whose card is showing. Hover wins over pin; a key that no longer exists shows nothing. */
export function cardTarget(s: UiState, c: Content): Target | null {
  if (s.shell !== "strip") return null;
  const key = s.hover ?? s.pinned;
  return targets(c).find((t) => t.key === key) ?? null;
}

// ---------- layout ----------
export interface Layout {
  readonly shell: Shell;
  /** Body: the strip, tab or settings block fused to the edge. */
  readonly bodyW: number;
  readonly bodyH: number;
  /** Card, left of the body. cardW 0 when closed. */
  readonly cardW: number;
  readonly cardH: number;
  readonly cardY: number;
  /** The card's edge is flush with this end of the strip. */
  readonly joinTop: boolean;
  readonly joinBottom: boolean;
  readonly gear: boolean;
  /** The OS window must equal this. */
  readonly winW: number;
  readonly winH: number;
  /** Drawn parts of the window; everything else lets clicks through. */
  readonly solid: readonly SolidRect[];
  /** Where the pointer counts as inside: `solid` without the empty desktop around the tab's ends and the gear. */
  readonly hit: readonly SolidRect[];
}

const usageBlockH = G.padTop + PROVIDERS.length * G.usageSlot + G.dividerH;
const projectsBodyH = (shown: number, hidden: number): number => usageBlockH + shown * G.projectSlot + (hidden > 0 ? G.moreH : 0) + G.padBottom;
const gearRoom = G.gearGap + G.gearD + G.gearTail;

export const stripHeight = (c: Content): number =>
  c.area.tag === "projects" ? projectsBodyH(c.area.shown.length, c.area.hidden) : usageBlockH + G.statusH + G.padBottom;

/** The tallest strip that still fits the work area, with its top flare, its gear and spring room above and below. */
export const maxBodyHeight = (availH: number): number => availH - G.flare - gearRoom - 2 * G.slack;

/** The body's y in the full-height window: centred on the work area's midline, unless the flare or the gear would leave the screen. */
export function bodyTop(availH: number, bodyH: number, gear: boolean): number {
  const lowest = availH - (gear ? gearRoom : G.flare) - bodyH;
  return Math.max(G.flare, Math.min(Math.round((availH - bodyH) / 2), lowest));
}

const ERROR_H = 36;
export function cardHeight(card: CardVM, hasError: boolean): number {
  switch (card.kind) {
    case "usage": return 184;
    case "message": return card.button === null ? 104 : 142;
    case "project": return (card.latestTitle === null ? 176 : 196) + (hasError ? ERROR_H : 0);
  }
}

export function computeLayout(s: UiState, c: Content, target: Target | null, hasError = false): Layout {
  const f = G.flare;
  let bodyW: number = G.collapsedW;
  let bodyH: number = G.collapsedH;
  if (s.shell === "strip") { bodyW = G.stripW; bodyH = stripHeight(c); }
  if (s.shell === "settings") { bodyW = G.settingsW; bodyH = G.settingsH; }

  let cardW = 0, cardH = 100, cardY = 0, joinTop = false, joinBottom = false;
  if (target) {
    cardW = G.cardW;
    cardH = cardHeight(target.card, hasError);
    cardY = Math.round(target.centerY - cardH / 2);
    joinTop = cardY < G.joinGap;
    joinBottom = bodyH - (joinTop ? cardH : cardY + cardH) < G.joinGap;
    if (joinBottom && !joinTop) joinTop = bodyH - cardH < G.joinGap;
    if (joinTop && joinBottom) { cardY = 0; cardH = bodyH; }
    else if (joinTop) cardY = 0;
    else if (joinBottom) cardY = bodyH - cardH;
  }
  const gear = s.shell !== "collapsed";
  const winH = f + bodyH + (gear ? gearRoom : f);
  const winW = bodyW + cardW;
  const solid: SolidRect[] = [{ x: cardW, y: 0, w: bodyW, h: winH }];
  const hit: SolidRect[] = [{ x: cardW, y: f, w: bodyW, h: bodyH }, { x: winW - f, y: 0, w: f, h: f + bodyH + f }];
  if (gear) hit.push({ x: winW - (G.stripW + G.gearD) / 2, y: f + bodyH, w: G.gearD, h: G.gearGap + G.gearD });
  if (cardW > 0) {
    const above = joinTop ? 0 : G.cardFillet, below = joinBottom ? 0 : G.cardFillet;
    const card = [{ x: 0, y: f + cardY, w: cardW, h: cardH }, { x: cardW - G.cardFillet, y: f + cardY - above, w: G.cardFillet, h: cardH + above + below }];
    solid.push(...card);
    hit.push(...card);
  }
  return { shell: s.shell, bodyW, bodyH, cardW, cardH, cardY, joinTop, joinBottom, gear, winW, winH, solid, hit };
}
