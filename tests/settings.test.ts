import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { SnapshotSchema, type Connection, type Day, type LimitWindow, type Settings, type Snapshot } from "../src/contract";
import { axisTicks, chartView, connectionText, limitView, projectsIn, projectsNote, shareText, statsText } from "../src/settings/model";
import { createSaver, followSettings } from "../src/settings/saver";
import { createMockBackend } from "../src/mock";

const MIN = 60_000, HOUR = 60 * MIN;
const NOW = new Date(2026, 11, 22, 13, 35).getTime();
const connected: Connection = { kind: "connected" };
const known = (usedPercent: number, resetsAtMs = NOW + 130 * MIN): LimitWindow => ({ kind: "known", usedPercent, resetsAtMs, capturedAtMs: NOW - 3 * MIN });
const fixture = (): Snapshot => SnapshotSchema.parse(JSON.parse(readFileSync(new URL("../fixtures/contract.json", import.meta.url), "utf8")).snapshot);

describe("limits", () => {
  it("shows the percentage, the reset time and its age", () => {
    const v = limitView(known(37.5), "claude", connected, NOW);
    expect(v).toMatchObject({ percent: "37%", fill: 37.5, level: "normal", status: "", updated: "Updated 3m ago" });
    expect(v.detail).toMatch(/^Resets in 2h 10m, at 3:45\sPM$/i);
  });
  it("names the weekday when the reset is on another day", () => {
    expect(limitView(known(10, NOW + 76 * HOUR), "claude", connected, NOW).detail).toMatch(/^Resets in 3d 4h, Fri 5:35\sPM$/i);
  });
  it("says in words how close the limit is", () => {
    expect([79.9, 80, 95, 100].map((p) => limitView(known(p), "claude", connected, NOW).status)).toEqual(["", "Getting close", "Almost at the limit", "Limit reached"]);
  });
  it("never draws past a full meter", () => {
    expect(limitView(known(104), "claude", connected, NOW).fill).toBe(100);
  });
  it("never shows an unknown limit as 0% and says why", () => {
    const kinds: Connection[] = [connected, { kind: "notConnected" }, { kind: "otherStatusLine" }, { kind: "unreadable", message: "bad" }];
    const views = kinds.map((c) => limitView({ kind: "unknown" }, "claude", c, NOW));
    expect(views.map((v) => v.percent)).toEqual(["–", "–", "–", "–"]);
    expect(new Set(views.map((v) => v.detail)).size).toBe(4);
  });
  it("drops the old percentage once the window ends, even before the backend says so", () => {
    const v = limitView(known(90, NOW), "claude", connected, NOW);
    expect(v).toMatchObject({ percent: "–", level: "none" });
    expect(v.detail).toMatch(/^Reset at 1:35\sPM\. New usage appears after your next message\.$/i);
  });
  it("Gemini and Astra wait for T3 Code whatever Claude's connection is", () => {
    for (const id of ["gemini", "codex"] as const) {
      expect(limitView({ kind: "unknown" }, id, { kind: "notConnected" }, NOW).detail).toBe("Waiting for T3 Code to report usage.");
    }
  });
  it("explains every state that is not connected", () => {
    expect(connectionText(connected)).toBeNull();
    expect(connectionText({ kind: "unreadable", message: "not valid JSON" })).toContain("not valid JSON");
    expect(connectionText({ kind: "otherStatusLine" })).toContain("left alone");
  });
});

describe("projects", () => {
  it("lists only projects touched today under Today", () => {
    const s = fixture();
    expect(projectsIn(s.projects, "today").map((p) => p.name)).toEqual(["App"]);
    expect(projectsIn(s.projects, "last7Days").map((p) => p.name)).toEqual(["App", "Old"]);
  });
  it("explains an empty list", () => {
    const s = fixture();
    expect(projectsNote(s, "today")).toBeNull();
    expect(projectsNote({ ...s, projects: s.projects.slice(1) }, "today")).toBe("Nothing yet today.");
    expect(projectsNote({ ...s, projects: [] }, "last7Days")).toBe("No projects in the last 7 days.");
    expect(projectsNote({ ...s, scan: { ...s.scan, complete: false } }, "today")).toContain("Reading");
    expect(projectsNote({ ...s, projects: [], scan: { ...s.scan, logsDirFound: false } }, "today")).toContain("No Claude Code logs");
  });
  it("words shares and activity", () => {
    expect([0, 0.004, 0.125, 1].map(shareText)).toEqual(["0%", "<1%", "13%", "100%"]);
    expect(statsText({ activeMs: 90 * MIN, share: 1, sessions: 1 })).toBe("1h 30m · 1 session");
  });
});

describe("active time chart", () => {
  const days = (...hours: number[]): Day[] => hours.map((x, i) => ({ date: `2026-12-${16 + i}`, activeMs: x * HOUR }));
  it("has an all-zero state", () => {
    expect(chartView(days(0, 0, 0, 0, 0, 0, 0))).toBeNull();
  });
  it("labels days, marks today and keeps bars inside the axis", () => {
    const v = chartView(days(1, 0, 2, 0, 0, 6.5, 3));
    expect(v?.bars.map((b) => b.label)).toEqual(["Wed", "Thu", "Fri", "Sat", "Sun", "Mon", "Today"]);
    expect(v?.bars.every((b) => b.ratio >= 0 && b.ratio <= 1)).toBe(true);
    expect(v?.summary).toBe("12h 30m in the last 7 days. Most on Monday, 6h 30m.");
  });
  it("totals in hours, not days", () => {
    expect(chartView(days(10, 10, 10, 0, 0, 0, 0.5))?.summary).toContain("30h 30m in the last 7 days");
  });
  it.each([1 * MIN, 50 * MIN, 5 * HOUR, 24 * HOUR, 100 * HOUR])("covers %d ms with few gridlines", (max) => {
    const ticks = axisTicks(max);
    expect(ticks[0]).toBe(0);
    expect(ticks.at(-1)).toBeGreaterThanOrEqual(max);
    expect(ticks.length).toBeLessThanOrEqual(4);
  });
});

describe("saving preferences", () => {
  const start: Settings = { alertsEnabled: true, startWithWindows: false, openOnHover: true, showAgentMonitor: true, monitorInBackground: false };
  function setup() {
    const calls: { sent: Settings; ok: () => void; fail: (e: unknown) => void }[] = [];
    const seen: { shown: Settings; error: unknown }[] = [];
    const saver = createSaver(start, (sent) => new Promise((res, rej) => calls.push({ sent, ok: () => res(sent), fail: rej })), (shown, error) => seen.push({ shown, error }));
    return { calls, seen, saver };
  }
  const settle = (): Promise<void> => new Promise((r) => setTimeout(r));

  it("saves one at a time and ends on the last choice", async () => {
    const { calls, saver } = setup();
    void saver.change({ alertsEnabled: false });
    void saver.change({ startWithWindows: true });
    void saver.change({ alertsEnabled: true });
    expect(calls).toHaveLength(1);
    calls[0]?.ok(); await settle();
    expect(calls[1]?.sent).toEqual({ ...start, startWithWindows: true });
    calls[1]?.ok(); await settle();
    expect(calls).toHaveLength(2);
    expect(saver.shown).toEqual({ ...start, startWithWindows: true });
  });
  it("saves a change to open on hover alone", async () => {
    const { calls, saver } = setup();
    void saver.change({ openOnHover: false });
    expect(calls[0]?.sent).toEqual({ ...start, openOnHover: false });
    calls[0]?.ok(); await settle();
    expect(saver.shown.openOnHover).toBe(false);
  });
  it("saves a change to the agent monitor alone", async () => {
    const { calls, saver } = setup();
    void saver.change({ showAgentMonitor: false });
    expect(calls[0]?.sent).toEqual({ ...start, showAgentMonitor: false });
  });
  it("keeps the background choice when the monitor is hidden", async () => {
    const { calls, saver } = setup();
    void saver.change({ monitorInBackground: true });
    calls[0]?.ok(); await settle();
    void saver.change({ showAgentMonitor: false });
    expect(calls[1]?.sent).toEqual({ ...start, monitorInBackground: true, showAgentMonitor: false });
  });
  it("goes back and reports when a save fails", async () => {
    const { calls, seen, saver } = setup();
    void saver.change({ startWithWindows: true });
    calls[0]?.fail("denied"); await settle();
    expect(seen.at(-1)).toEqual({ shown: start, error: "denied" });
  });
  it("ignores the echo of an older save while a newer one runs", async () => {
    const { calls, saver } = setup();
    void saver.change({ alertsEnabled: false });
    saver.receive(start);
    calls[0]?.ok(); await settle();
    expect(saver.shown.alertsEnabled).toBe(false);
  });
});

describe("following preferences", () => {
  it("keeps an event that overtakes the initial settings read", async () => {
    const backend = createMockBackend();
    const first = await backend.call("get_settings", {});
    const call = backend.call.bind(backend);
    const seen: boolean[] = [];
    await followSettings({ ...backend, call: async () => {
      await call("set_settings", { settings: { ...first, openOnHover: false } });
      return first as never;
    } }, (s) => seen.push(s.openOnHover));
    expect(seen).toEqual([false]);
  });
  it("reports the stored value, then every change", async () => {
    const backend = createMockBackend();
    const seen: boolean[] = [];
    await followSettings(backend, (s) => seen.push(s.openOnHover));
    const settings = await backend.call("get_settings", {});
    await backend.call("set_settings", { settings: { ...settings, openOnHover: false } });
    expect(seen).toEqual([true, false]);
  });
});
