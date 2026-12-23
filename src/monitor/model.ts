/** What the agent monitor says and how big it is. Pure. */
import type { AgentProvider, AgentStatus, AgentsSnapshot, MonitorSize } from "../contract";

/** Logical px. Mirrors the sizes in src-tauri/src/monitor.rs. */
export const PILL = { widthPx: 176, heightPx: 40 } as const;
export const CARD = { widthPx: 320, maxHeightPx: 440 } as const;

/** The pill, else the size the user chose, else one that follows the content. */
export const monitorSize = (collapsed: boolean, contentHeight: number, custom: MonitorSize | null = null): MonitorSize =>
  collapsed ? { ...PILL }
    : custom ? { ...custom }
    : { widthPx: CARD.widthPx, heightPx: Math.min(CARD.maxHeightPx, Math.max(PILL.heightPx, Math.ceil(contentHeight))) };

export type Dot = "working" | "input" | "idle";
export interface Headline {
  dot: Dot;
  text: string;
  /** One per provider with an active agent. */
  providers: AgentProvider[];
}

export function headline(s: AgentsSnapshot | null): Headline {
  if (!s) return { dot: "idle", text: "Loading…", providers: [] };
  const active = new Set(s.active.map((a) => a.provider));
  // The order the rest of the app lists providers in.
  const providers = (Object.keys(providerKey) as AgentProvider[]).filter((p) => active.has(p));
  const input = s.needsInputCount;
  const dot: Dot = input > 0 ? "input" : s.workingCount > 0 ? "working" : "idle";
  const text = input > 0 ? `${input} need${input === 1 ? "s" : ""} input`
    : s.workingCount > 0 ? `${s.workingCount} working`
    : s.active.length > 0 ? `${s.active.length} waiting`
    : "All idle";
  return { dot, text, providers };
}

/** The class suffix that colours a provider's badge and pip. */
export const providerKey: Record<AgentProvider, "claude" | "gemini" | "astra" | "cli"> = {
  Claude: "claude", Gemini: "gemini", "GPT Astra": "astra", CLI: "cli",
};

export const STATUS_TEXT: Record<AgentStatus, string> = {
  working: "Working", waiting: "Waiting", needsInput: "Needs input", completed: "Completed", failed: "Failed", cancelled: "Stopped",
};

export const STATUS_ICON: Record<AgentStatus, string> = {
  working: "●", waiting: "…", needsInput: "!", completed: "✓", failed: "⚠", cancelled: "■",
};

/** A running timer: "24s", "1m 24s", "2h 5m". */
export function elapsedText(startedAtMs: number, nowMs: number): string {
  const s = Math.max(0, Math.floor((nowMs - startedAtMs) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}
