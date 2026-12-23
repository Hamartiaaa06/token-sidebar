/** What the full window says. Pure. */
import type { Activity, Connection, Day, LimitWindow, Project, ProviderId, ScanInfo, Snapshot } from "../contract";
import { activeText, agoText, clockText, durationText, levelOf, percentText, wholePercent, type Level } from "../usage";

export type Range = "today" | "last7Days";

const HOUR = 3_600_000;

// ---------- usage ----------
export interface LimitView {
  percent: string;
  /** 0..100, what the meter draws. */
  fill: number;
  level: Level;
  /** The level in words, so colour is never the only sign. */
  status: string;
  detail: string;
  updated: string;
}

const UNKNOWN_REASON: Record<Connection["kind"], string> = {
  connected: "Waiting for your next Claude Code message.",
  notConnected: "Not connected.",
  otherStatusLine: "Not available with your other status line.",
  unreadable: "Not available until your settings file can be read.",
};

/** A window can end between two backend updates. Its old percentage must not stay on screen. */
function expire(w: LimitWindow, nowMs: number): LimitWindow {
  return w.kind === "known" && w.resetsAtMs <= nowMs ? { kind: "reset", resetAtMs: w.resetsAtMs, capturedAtMs: w.capturedAtMs } : w;
}

function resetsText(resetsAtMs: number, nowMs: number): string {
  const left = resetsAtMs - nowMs;
  const sameDay = new Date(resetsAtMs).toDateString() === new Date(nowMs).toDateString();
  return `Resets in ${left < 60_000 ? "less than a minute" : durationText(left)}, ${sameDay ? "at " : ""}${clockText(resetsAtMs, nowMs)}`;
}

export function limitView(reported: LimitWindow, provider: ProviderId, connection: Connection, nowMs: number): LimitView {
  const w = expire(reported, nowMs);
  const empty = { percent: "–", fill: 0, level: "none", status: "" } as const;
  if (w.kind === "unknown") return { ...empty, detail: provider === "claude" ? UNKNOWN_REASON[connection.kind] : "Waiting for T3 Code to report usage.", updated: "" };
  const updated = `Updated ${agoText(w.capturedAtMs, nowMs)}`;
  if (w.kind === "reset") return { ...empty, detail: `Reset at ${clockText(w.resetAtMs, nowMs)}. New usage appears after your next message.`, updated };
  const level = levelOf(w);
  return {
    percent: percentText(w.usedPercent),
    fill: Math.min(100, w.usedPercent),
    level,
    status: wholePercent(w.usedPercent) >= 100 ? "Limit reached" : level === "danger" ? "Almost at the limit" : level === "warn" ? "Getting close" : "",
    detail: resetsText(w.resetsAtMs, nowMs),
    updated,
  };
}

export function connectionText(c: Connection): string | null {
  switch (c.kind) {
    case "connected": return null;
    case "notConnected": return "Shows Claude's limits from Claude Code. Adds a status line to your Claude Code settings; the file is backed up first.";
    case "otherStatusLine": return "You already have another status line in Claude Code. It was left alone, so Claude's limits can't be read from it.";
    case "unreadable": return `Your Claude Code settings could not be read: ${c.message}`;
  }
}

// ---------- projects ----------
export const activityIn = (p: Project, range: Range): Activity => p[range];

export function projectsIn(projects: readonly Project[], range: Range): Project[] {
  return range === "last7Days" ? [...projects] : projects.filter((p) => p.working || p.today.activeMs > 0 || p.today.sessions > 0);
}

export const lastActiveText = (p: Project, nowMs: number): string => (p.working ? "Working now" : `Active ${agoText(p.lastActiveMs, nowMs)}`);
export const shareText = (share: number): string => (share > 0 && share < 0.01 ? "<1%" : `${Math.round(share * 100)}%`);
export const statsText = (a: Activity): string => `${activeText(a.activeMs)} · ${a.sessions} ${a.sessions === 1 ? "session" : "sessions"}`;

/** Why the logs give an incomplete picture, or null when there is nothing to say. */
export function scanText(scan: ScanInfo): string | null {
  if (!scan.complete) return "Reading your Claude Code logs…";
  if (!scan.logsDirFound) return "No Claude Code logs found on this PC.";
  return scan.lastError === null ? null : `Some logs could not be read: ${scan.lastError}`;
}

export function projectsNote(s: Snapshot, range: Range): string | null {
  const scan = scanText(s.scan);
  if (scan || projectsIn(s.projects, range).length > 0) return scan;
  return range === "today" ? "Nothing yet today." : "No projects in the last 7 days.";
}

// ---------- active time ----------
const STEPS_H = [0.25, 0.5, 1, 2, 3, 4, 6, 8, 12, 24];

/** Gridlines from 0 up to a round number at or above the tallest day, at most 3 above the baseline. */
export function axisTicks(maxMs: number): number[] {
  const step = HOUR * (STEPS_H.find((s) => maxMs <= s * 3 * HOUR) ?? Math.ceil(maxMs / HOUR / 3));
  const count = Math.max(1, Math.ceil(maxMs / step));
  return Array.from({ length: count + 1 }, (_, i) => i * step);
}

function weekday(d: Day, style: "short" | "long"): string {
  const [y = 0, m = 1, day = 1] = d.date.split("-").map(Number);
  return new Date(y, m - 1, day).toLocaleDateString("en-PH", { weekday: style });
}

export interface BarView { label: string; value: string; spoken: string; ratio: number; today: boolean }
export interface ChartView { ticks: { label: string; ratio: number }[]; bars: BarView[]; summary: string }

/** null when no day has any active time. Today is the last day. */
export function chartView(days: readonly Day[]): ChartView | null {
  const best = days.reduce<Day | null>((a, d) => (d.activeMs > (a?.activeMs ?? 0) ? d : a), null);
  if (!best) return null;
  const ticks = axisTicks(best.activeMs);
  const top = ticks.at(-1) ?? best.activeMs;
  const total = days.reduce((sum, d) => sum + d.activeMs, 0);
  const isToday = (d: Day): boolean => d === days.at(-1);
  return {
    ticks: ticks.map((t) => ({ label: t === 0 ? "0" : activeText(t), ratio: t / top })),
    bars: days.map((d) => {
      const today = isToday(d);
      return { label: today ? "Today" : weekday(d, "short"), value: activeText(d.activeMs), spoken: `${today ? "Today" : weekday(d, "long")}: ${activeText(d.activeMs)}`, ratio: d.activeMs / top, today };
    }),
    summary: `${activeText(total)} in the last 7 days. Most ${isToday(best) ? "today" : `on ${weekday(best, "long")}`}, ${activeText(best.activeMs)}.`,
  };
}
