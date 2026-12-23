/** Shared meaning and wording of usage limits and times. Pure, used by the sidebar and the full window. */
import type { LimitWindow, ProviderId, ProviderLimits, Snapshot } from "./contract";

/** `short` fits under a ring in the strip. */
export const PROVIDERS: readonly { readonly id: ProviderId; readonly name: string; readonly short: string }[] = [
  { id: "claude", name: "Claude", short: "Claude" },
  { id: "gemini", name: "Gemini", short: "Gemini" },
  { id: "codex", name: "GPT Astra", short: "Astra" },
];
export function providerLimits(snap: Snapshot | null, id: ProviderId): Pick<ProviderLimits, "fiveHour" | "sevenDay"> {
  return snap?.limits.providers.find((p) => p.id === id) ?? { fiveHour: { kind: "unknown" }, sevenDay: { kind: "unknown" } };
}

export type Level = "none" | "normal" | "warn" | "danger";
const SEVERITY: Record<Level, number> = { none: 0, normal: 1, warn: 2, danger: 3 };
export const worstLevel = (levels: readonly Level[]): Level => levels.reduce<Level>((a, b) => (SEVERITY[b] > SEVERITY[a] ? b : a), "none");
/** warn at 80%, the same point as the notification; danger at 95%. */
export function levelOf(w: LimitWindow): Level {
  if (w.kind !== "known") return "none";
  const percent = wholePercent(w.usedPercent);
  return percent >= 95 ? "danger" : percent >= 80 ? "warn" : "normal";
}
/** Rounds down (with room for float noise, as limits.rs does), so 79.6% never reads as 80% before the warning and 99.7% never reads as full. */
export const wholePercent = (p: number): number => Math.min(100, Math.max(0, Math.floor(p + 1e-6)));
export const percentText = (p: number): string => `${wholePercent(p)}%`;

export function durationText(ms: number): string {
  const min = Math.floor(Math.max(0, ms) / 60_000);
  if (min < 1) return "<1m";
  if (min < 60) return `${min}m`;
  const h = Math.floor(min / 60);
  if (h < 24) return min % 60 === 0 ? `${h}h` : `${h}h ${min % 60}m`;
  const d = Math.floor(h / 24);
  return h % 24 === 0 ? `${d}d` : `${d}d ${h % 24}h`;
}
/** Working time reads better as "52h 10m" than as "2d 4h". */
export function activeText(ms: number): string {
  if (ms <= 0) return "0m";
  const min = Math.floor(ms / 60_000);
  return min < 24 * 60 ? durationText(ms) : min % 60 === 0 ? `${min / 60}h` : `${Math.floor(min / 60)}h ${min % 60}m`;
}
export const agoText = (thenMs: number, nowMs: number): string => (nowMs - thenMs < 60_000 ? "just now" : `${durationText(nowMs - thenMs)} ago`);

export function clockText(ms: number, nowMs: number): string {
  const d = new Date(ms);
  const time = d.toLocaleTimeString("en-PH", { hour: "numeric", minute: "2-digit" });
  return d.toDateString() === new Date(nowMs).toDateString() ? time : `${d.toLocaleDateString("en-PH", { weekday: "short" })} ${time}`;
}
