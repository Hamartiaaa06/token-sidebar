import { describe, expect, it } from "vitest";
import type { Connection, LimitWindow, Project, ProviderId, ProviderLimits, Snapshot } from "../src/contract";
import {
  bodyTop, buildContent, cardTarget, computeLayout, G, initialUi, initials, maxBodyHeight, reduce, stripHeight, targets,
  type CardVM, type Content, type LimitRow, type SettingsButton, type UiEvent, type UiState, type UsageVM,
} from "../src/sidebar/model";

const MIN = 60_000, HOUR = 60 * MIN, DAY = 24 * HOUR;
const NOW = new Date(2026, 11, 22, 13, 35).getTime();
const ROOMY = 2000;

const known = (usedPercent: number, inMs = 2 * HOUR + 10 * MIN): LimitWindow => ({ kind: "known", usedPercent, resetsAtMs: NOW + inMs, capturedAtMs: NOW - 3 * MIN });
const project = (i: number, over: Partial<Project> = {}): Project => ({
  projectKey: `C--work-p${i}`, name: `Project ${i}`, colorIndex: i, working: false, lastActiveMs: NOW - 2 * HOUR, latestTitle: "Made-up title", folderFound: true,
  today: { activeMs: 0, share: 0, sessions: 0 }, last7Days: { activeMs: 90 * MIN, share: 0.25, sessions: 1 }, ...over,
});
interface Setup { five?: LimitWindow; week?: LimitWindow; gemini?: [LimitWindow, LimitWindow]; astra?: [LimitWindow, LimitWindow]; connection?: Connection; projects?: Project[]; complete?: boolean; logs?: boolean }
const snap = (o: Setup = {}): Snapshot => ({
  generatedAtMs: NOW,
  limits: {
    connection: o.connection ?? { kind: "connected" },
    providers: [
      provider("claude", "Claude", [o.five ?? known(37.9), o.week ?? known(41)]),
      provider("gemini", "Gemini", o.gemini ?? [known(3.5), known(12)]),
      provider("codex", "GPT Astra", o.astra ?? [known(8), known(1)]),
    ],
  },
  projects: o.projects ?? [], days: [], scan: { complete: o.complete ?? true, logsDirFound: o.logs ?? true, files: 1, lastError: null },
});
const provider = (id: ProviderId, name: string, [fiveHour, sevenDay]: [LimitWindow, LimitWindow]): ProviderLimits => ({ id, name, fiveHour, sevenDay });
const ring = (c: Content, i = 0): UsageVM => c.usage[i] as UsageVM;
const rows = (u: UsageVM): readonly LimitRow[] => (u.card.kind === "usage" ? u.card.limits : []);
const many = (n: number): Project[] => Array.from({ length: n }, (_, i) => project(i));
const build = (o: Setup = {}, now = NOW, max = ROOMY): Content => buildContent(snap(o), null, now, max);
const run = (events: UiEvent[], from: UiState = initialUi): UiState => events.reduce(reduce, from);
const message = (c: CardVM): string => (c.kind === "message" ? c.text : "");
const shownCount = (c: Content): number => (c.area.tag === "projects" ? c.area.shown.length : 0);

describe("provider rings", () => {
  it("has one ring each for Claude, Gemini and Astra, showing the 5-hour percentage", () => {
    const c = build();
    expect(c.usage.map((u) => [u.key, u.name, u.center])).toEqual([["provider:claude", "Claude", "37%"], ["provider:gemini", "Gemini", "3%"], ["provider:codex", "Astra", "8%"]]);
    expect(ring(c).fill).toBeCloseTo(37.9);
  });
  it("its card has both limits with their reset times, and the update time", () => {
    const astra = ring(build({ astra: [known(8), known(41, 3 * DAY)] }), 2);
    expect(astra.card).toMatchObject({ kind: "usage", title: "GPT Astra", updated: "Updated 3m ago" });
    const [five, week] = rows(astra);
    expect(five).toMatchObject({ label: "5-hour session", value: "8%", fill: 8 });
    expect(five?.note).toMatch(/^Resets in 2h 10m, at 3:45\sPM$/i);
    expect(week).toMatchObject({ label: "Weekly", value: "41%" });
    expect(week?.note).toMatch(/^Resets in 3d, Fri 1:35\sPM$/i);
  });
  it.each<[number, string]>([[79.9, "normal"], [79.99999999, "warn"], [80, "warn"], [94.9, "warn"], [95, "danger"], [130, "danger"]])("%d%% is %s", (p, level) => {
    const c = build({ five: known(p), week: known(1), gemini: [known(1), known(1)], astra: [known(1), known(1)] });
    expect(ring(c).level).toBe(level);
    expect(c.alert).toBe(level);
    expect(ring(c).fill).toBeLessThanOrEqual(100);
    if (p > 100) expect(ring(c).center).toBe("100%");
  });
  it("a ring takes the worse of its two limits, and the tab the worst of all providers", () => {
    const c = build({ gemini: [known(3), known(82)], astra: [known(97), known(5)] });
    expect(c.usage.map((u) => u.level)).toEqual(["normal", "warn", "danger"]);
    expect(ring(c, 1).center).toBe("3%");
    expect(c.alert).toBe("danger");
    expect(build({ gemini: [known(3), known(82)] }).alert).toBe("warn");
  });
  it("turns into Reset by itself once the reset time passes, never 0%", () => {
    const u = ring(build({ five: known(90, MIN) }, NOW + MIN));
    expect(u).toMatchObject({ center: "Reset", state: "reset", level: "normal" });
    expect(rows(u)[0]?.note).toMatch(/^Reset at 1:36\sPM$/i);
  });
  it("shows a dash for a limit that was not reported", () => {
    const u = ring(build({ gemini: [{ kind: "unknown" }, known(12)] }), 1);
    expect(u).toMatchObject({ center: "–", state: "unknown" });
    expect(rows(u).map((r) => r.value)).toEqual(["–", "12%"]);
  });
  it.each<[Connection, RegExp, SettingsButton]>([
    [{ kind: "notConnected" }, /^Not connected\. Open settings to connect\.$/, "Connect…"],
    [{ kind: "connected" }, /^Waiting for Claude Code's next reply\.$/, null],
    [{ kind: "otherStatusLine" }, /another status line/, "Open settings"],
    [{ kind: "unreadable", message: "x" }, /can't be read/, "Open settings"],
  ])("Claude without any reading says why: %o", (connection, text, button) => {
    const u = ring(build({ connection, five: { kind: "unknown" }, week: { kind: "unknown" } }));
    expect(u.center).toBe("–");
    expect(message(u.card)).toMatch(text);
    expect(u.card.kind === "message" && u.card.button).toBe(button);
  });
  it("Gemini without any reading waits for T3 Code, whatever Claude's connection is", () => {
    const u = ring(build({ connection: { kind: "notConnected" }, gemini: [{ kind: "unknown" }, { kind: "unknown" }] }), 1);
    expect(u.card).toMatchObject({ kind: "message", title: "Gemini", text: "Waiting for T3 Code to report usage.", button: null });
  });
});

describe("projects", () => {
  it("shows at most six and counts the rest", () => {
    expect(build({ projects: many(6) }).area).toMatchObject({ hidden: 0 });
    const c = build({ projects: many(9) });
    expect(shownCount(c)).toBe(6);
    expect(c.area).toMatchObject({ hidden: 3 });
  });
  it("shows fewer on a short screen, and what it shows fits", () => {
    for (let max = 290; max < 660; max += 10) {
      const c = build({ projects: many(9) }, NOW, max);
      expect(stripHeight(c)).toBeLessThanOrEqual(max);
      expect(shownCount(c) + (c.area.tag === "projects" ? c.area.hidden : 0)).toBe(9);
    }
  });
  it("says everything in the accessible name, since the ring has no label", () => {
    const c = build({ projects: [project(1, { name: "Site", working: true })] });
    const aria = c.area.tag === "projects" ? c.area.shown[0]?.aria : "";
    for (const part of ["Site", "Working now", "Made-up title", "1h 30m active", "25%", "1 session."]) expect(aria).toContain(part);
  });
  it("keeps relative time moving", () => {
    const text = (now: number): unknown => { const t = targets(build({ projects: [project(1)] }, now))[3]; return t?.card.kind === "project" && t.card.activity; };
    expect(text(NOW)).toBe("Active 2h ago");
    expect(text(NOW + 5 * MIN)).toBe("Active 2h 5m ago");
  });
  it("tells a tiny share from none", () => {
    const share = (s: number): unknown => { const t = targets(build({ projects: [project(1, { last7Days: { activeMs: 1, share: s, sessions: 1 } })] }))[3]; return t?.card.kind === "project" && t.card.stats[1]; };
    expect(share(0.004)).toBe("<1%");
    expect(share(0)).toBe("0%");
  });
  it.each<[string, Setup, string]>([["first scan", { complete: false }, "scanning"], ["no logs folder", { logs: false }, "noLogs"], ["nothing recent", {}, "noProjects"]])("%s keeps the usage rings", (_n, o, state) => {
    const c = build(o);
    expect(c.area).toMatchObject({ tag: "status", state });
    expect(c.usage.map((u) => u.center)).toEqual(["37%", "3%", "8%"]);
  });
  it("shows projects found so far while the scan runs", () => {
    expect(shownCount(build({ complete: false, projects: many(2) }))).toBe(2);
  });
  it("reports a failed first load", () => {
    const c = buildContent(null, "boom", NOW, ROOMY);
    expect(c.area).toMatchObject({ tag: "status", state: "error" });
    expect(c.usage.map((u) => u.center)).toEqual(["–", "–", "–"]);
  });
  it("makes initials", () => {
    expect(["Startups or Builds", "new-game-project", "Claude", "日本 語", "--"].map(initials)).toEqual(["SO", "NG", "CL", "日語", "?"]);
  });
});

describe("open, pin and close", () => {
  const c = build({ projects: many(2) });
  const key = "project:C--work-p1";
  it("a pin keeps the card after the pointer leaves", () => {
    const s = run([{ t: "ringEnter", key }, { t: "pin", key }, { t: "leave" }]);
    expect(s.shell).toBe("strip");
    expect(cardTarget(s, c)?.key).toBe(key);
  });
  it("hovering another ring shows it, then the pinned card returns", () => {
    const s = run([{ t: "ringEnter", key }, { t: "pin", key }, { t: "ringEnter", key: "provider:gemini" }]);
    expect(cardTarget(s, c)?.key).toBe("provider:gemini");
    expect(cardTarget(reduce(s, { t: "ringLeave", key: "provider:gemini" }), c)?.key).toBe(key);
  });
  it("unpinning while the pointer is inside does not collapse", () => {
    const pinned = run([{ t: "ringEnter", key }, { t: "pin", key }]);
    const s = reduce(pinned, { t: "pin", key });
    expect(s.shell).toBe("strip");
    expect(reduce(s, { t: "leave" }).shell).toBe("collapsed");
  });
  it("a pinned project that is gone does not hold the strip open", () => {
    const s = run([{ t: "ringEnter", key }, { t: "pin", key }, { t: "leave" }, { t: "keys", keys: ["provider:claude"] }]);
    expect(s).toMatchObject({ shell: "collapsed", pinned: null });
  });
  it("Escape closes everything, and settings return to where they came from", () => {
    expect(run([{ t: "ringEnter", key }, { t: "pin", key }, { t: "escape" }])).toEqual(initialUi);
    expect(run([{ t: "pin", key }, { t: "settings", open: true }, { t: "leave" }, { t: "settings", open: false }]).shell).toBe("strip");
    expect(run([{ t: "enter" }, { t: "settings", open: true }, { t: "leave" }, { t: "settings", open: false }]).shell).toBe("collapsed");
  });
});

describe("layout", () => {
  it.each([[1032, "1080p at 100%"], [826, "1080p at 125%"]])("six projects and +N fit a work area of %d (%s)", (avail) => {
    const c = build({ projects: many(9) }, NOW, maxBodyHeight(avail));
    expect(shownCount(c)).toBe(6);
  });
  it.each([1032, 826])("the tab, strip and settings panel sit on the midline of a work area of %d, on screen", (avail) => {
    const c = build({ projects: many(9) }, NOW, maxBodyHeight(avail));
    for (const events of [[], [{ t: "enter" }], [{ t: "settings", open: true }]] satisfies UiEvent[][]) {
      const l = computeLayout(run(events), c, null);
      const y = bodyTop(avail, l.bodyH, l.gear);
      expect(Math.abs(y + l.bodyH / 2 - avail / 2)).toBeLessThanOrEqual(0.5);
      expect(y - G.flare).toBeGreaterThanOrEqual(0);
      expect(y - G.flare + l.winH).toBeLessThanOrEqual(avail);
    }
  });
  it("moves off the midline only as far as the flare and the gear need to stay on screen", () => {
    expect(bodyTop(700, 600, true)).toBe(700 - 600 - G.gearGap - G.gearD - G.gearTail);
    expect(bodyTop(600, 600, true)).toBe(G.flare);
  });
  it("every card stays inside the strip's height, next to its ring, and is fully clickable", () => {
    for (let n = 0; n <= 7; n++) for (const title of [null, "T"]) for (const err of [false, true]) {
      const c = build({ projects: many(n).map((p) => ({ ...p, latestTitle: title })), connection: { kind: "notConnected" }, five: { kind: "unknown" }, week: { kind: "unknown" } });
      for (const t of targets(c)) {
        const s = run([{ t: "ringEnter", key: t.key }]);
        const l = computeLayout(s, c, cardTarget(s, c), err);
        expect(l.cardY).toBeGreaterThanOrEqual(0);
        expect(l.cardY + l.cardH).toBeLessThanOrEqual(l.bodyH);
        expect(l.cardY).toBeLessThan(t.centerY);
        expect(l.cardY + l.cardH).toBeGreaterThan(t.centerY);
        expect(l.solid).toContainEqual({ x: 0, y: G.flare + l.cardY, w: l.cardW, h: l.cardH });
        expect(l.solid).toContainEqual({ x: l.cardW, y: 0, w: l.bodyW, h: l.winH });
        for (const r of l.solid) { expect(r.x + r.w).toBeLessThanOrEqual(l.winW); expect(r.y + r.h).toBeLessThanOrEqual(l.winH); }
      }
    }
  });
});

it("the empty desktop beside the tab, the fillets and the gear does not count as inside", () => {
  const c = build({ projects: many(3) });
  const inside = (l: ReturnType<typeof computeLayout>, x: number, y: number): boolean => l.hit.some((r) => x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h);
  const tab = computeLayout(initialUi, c, null);
  expect(inside(tab, tab.winW - 16, G.flare + 26)).toBe(true);
  expect(inside(tab, tab.winW - 2, 10)).toBe(true);
  expect(inside(tab, 4, 4)).toBe(false);
  const strip = computeLayout(run([{ t: "enter" }]), c, null);
  const gearY = G.flare + strip.bodyH + G.gearGap + G.gearD / 2;
  expect(inside(strip, G.stripW / 2, gearY)).toBe(true);
  expect(inside(strip, 4, gearY)).toBe(false);
  for (const l of [tab, strip]) for (const r of l.hit) expect(l.solid.some((s) => r.x >= s.x && r.y >= s.y && r.x + r.w <= s.x + s.w && r.y + r.h <= s.y + s.h)).toBe(true);
});

describe("a pinned project", () => {
  const keys = (pinned: string | null, max = ROOMY): string[] => {
    const c = buildContent(snap({ projects: many(8) }), null, NOW, max, pinned);
    return c.area.tag === "projects" ? [...c.area.shown.map((p) => p.key), `+${c.area.hidden}`] : [];
  };
  it("stays on the strip when newer projects would push it out", () => {
    expect(keys("project:C--work-p7")).toEqual([0, 1, 2, 3, 4, 7].map((i) => `project:C--work-p${i}`).concat("+2"));
  });
  it("changes nothing while it is among the newest", () => {
    expect(keys("project:C--work-p1")).toEqual(keys(null));
  });
});

it("shows more than a day of active time in hours, like the full window", () => {
  const c = build({ projects: [project(0, { last7Days: { activeMs: 52 * HOUR + 10 * MIN, share: 1, sessions: 3 } })] });
  const card = c.area.tag === "projects" ? c.area.shown[0]?.card : undefined;
  expect(card?.kind === "project" && card.stats[0]).toBe("52h 10m");
});

it("the gap between the strip and the gear counts as inside, so a slow move to the gear keeps it open", () => {
  const c = buildContent(null, null, 0, 2000);
  const l = computeLayout({ ...initialUi, shell: "strip", inside: true }, c, null);
  const x = l.winW - G.stripW / 2;
  for (let y = G.flare + l.bodyH - 1; y < G.flare + l.bodyH + G.gearGap + G.gearD; y++) {
    expect(l.hit.some((r) => x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)).toBe(true);
  }
});
