import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Backend, ShortcutItem, ShortcutsState, SolidRect, WindowShape } from "../src/contract";
import {
  bodyTop, cardKey, computeLayout, configOf, createGroup, deleteGroup, G, groupCenterY, hiddenItems, hideItem, initialUi,
  itemsInGroup, maxBodyHeight, moveItem, placeMenu, reduce, renameGroup, searchItems, stripHeight, unhideItem,
  type UiEvent, type UiState,
} from "../src/shortcuts/model";
import { createSizer, dockFrame, type Size } from "../src/shortcuts/sizer";
import { createIntent } from "../src/shortcuts/intent";

const item = (id: string, name: string, groupId: string, hidden = false): ShortcutItem => ({
  id, name, groupId, hidden, path: `C:\\d\\${name}`, originalPath: `C:\\d\\${name}`, kind: "app", source: "desktop", iconDataUrl: null,
});
const state: ShortcutsState = {
  groups: [
    { id: "games", name: "Games", icon: "games", custom: false },
    { id: "tools", name: "Tools", icon: "tools", custom: false },
    { id: "mine", name: "Mine", icon: "custom", custom: true },
  ],
  items: [item("a", "Steam", "games"), item("b", "Visual Studio Code", "tools"), item("c", "Code Blocks", "mine"), item("d", "Secret Code", "tools", true)],
  vaultCount: 0,
  desktopCount: 4,
};
const names = (items: readonly ShortcutItem[]): string[] => items.map((i) => i.name);
const run = (...events: UiEvent[]): UiState => events.reduce(reduce, initialUi);

describe("items and search", () => {
  it("searches every group, skips hidden items, and puts names that start with the query first", () => {
    expect(names(searchItems(state.items, "code"))).toEqual(["Code Blocks", "Visual Studio Code"]);
    expect(names(searchItems(state.items, "  STUDIO code "))).toEqual(["Visual Studio Code"]);
    expect(searchItems(state.items, "zzz")).toEqual([]);
  });
  it("lists a group's visible items and the hidden ones apart", () => {
    expect(names(itemsInGroup(state.items, "tools"))).toEqual(["Visual Studio Code"]);
    expect(names(hiddenItems(state.items))).toEqual(["Secret Code"]);
  });
});

describe("config edits", () => {
  const config = configOf(state);
  it("saves what is on screen", () => {
    expect(config.overrides).toEqual({ a: "games", b: "tools", c: "mine", d: "tools" });
    expect(config.hiddenIds).toEqual(["d"]);
  });
  it("moves an item only to a group that exists", () => {
    expect(moveItem(config, "a", "mine").overrides["a"]).toBe("mine");
    expect(moveItem(config, "a", "nope")).toBe(config);
  });
  it("hides once and unhides", () => {
    expect(hideItem(hideItem(config, "a"), "a").hiddenIds).toEqual(["d", "a"]);
    expect(unhideItem(config, "d").hiddenIds).toEqual([]);
  });
  it("creates and renames groups, ignoring blank names", () => {
    expect(createGroup(config, "  Music ", "custom-1").groups.at(-1)).toEqual({ id: "custom-1", name: "Music", icon: "custom", custom: true });
    expect(createGroup(config, "   ", "custom-1")).toBe(config);
    expect(renameGroup(config, "games", " Play ").groups[0]?.name).toBe("Play");
    expect(renameGroup(config, "games", " ")).toBe(config);
  });
  it("deletes only custom groups, and lets their items fall back to the default", () => {
    const next = deleteGroup(config, "mine");
    expect(next.groups.map((g) => g.id)).toEqual(["games", "tools"]);
    expect(next.overrides).toEqual({ a: "games", b: "tools", d: "tools" });
    expect(deleteGroup(config, "games")).toBe(config);
  });
});

describe("state machine", () => {
  it("opens on hover and closes on leave", () => {
    const open = run({ t: "enter" }, { t: "ringEnter", key: "group:games" });
    expect(cardKey(open)).toBe("group:games");
    expect(reduce(open, { t: "leave" })).toMatchObject({ shell: "collapsed", hover: null });
  });
  it("keeps a pinned card after the pointer leaves, and hover wins over it", () => {
    const pinned = run({ t: "ringEnter", key: "group:games" }, { t: "pin", key: "group:games" }, { t: "leave" });
    expect(cardKey(pinned)).toBe("group:games");
    expect(cardKey(reduce(pinned, { t: "ringEnter", key: "group:tools" }))).toBe("group:tools");
  });
  it("does not let hover replace a card the user is typing in", () => {
    const typing = run({ t: "open", key: "search" }, { t: "hold", on: true }, { t: "ringEnter", key: "group:tools" });
    expect(cardKey(typing)).toBe("search");
    expect(cardKey(reduce(typing, { t: "hold", on: false }))).toBe("group:tools");
  });
  it("closes on a second click and on Escape", () => {
    expect(cardKey(run({ t: "pin", key: "manage" }, { t: "pin", key: "manage" }))).toBeNull();
    expect(run({ t: "open", key: "search" }, { t: "escape" })).toEqual(initialUi);
  });
  it("drops the card of a group that was deleted", () => {
    const s = run({ t: "open", key: "group:mine" }, { t: "keys", keys: ["search"] });
    expect(cardKey(s)).toBeNull();
  });
});

describe.each([1032, 826])("layout on a %ipx work area", (avail) => {
  const max = maxBodyHeight(avail);
  const mid = avail / 2;

  it("centres the 32x52 tab and the strip on the midline", () => {
    for (const shell of ["collapsed", "strip"] as const) {
      const l = computeLayout(shell, 6, max, null);
      const y = bodyTop(avail, l.bodyH, shell === "strip");
      expect(Math.abs(y + l.bodyH / 2 - mid)).toBeLessThanOrEqual(0.5);
    }
    expect(computeLayout("collapsed", 6, max, null)).toMatchObject({ bodyW: 32, bodyH: 52, winW: 32, winH: 92 });
  });

  it("opens the card to the right of the strip, inside the strip's height and on screen", () => {
    for (const groups of [3, 6, 20]) {
      const bodyH = stripHeight(groups, max);
      for (const at of [0, groups - 1]) {
        for (const items of [0, 4, 80, null]) {
          const l = computeLayout("strip", groups, max, { items, centerY: groupCenterY(at, groups, bodyH) });
          expect(l.winW).toBe(G.stripW + G.cardW);
          expect(l.cardY).toBeGreaterThanOrEqual(0);
          expect(l.cardY + l.cardH).toBeLessThanOrEqual(l.bodyH);
          // A gap at an end must leave room for the fillet.
          for (const gap of [l.cardY, l.bodyH - l.cardY - l.cardH]) expect(gap === 0 || gap >= G.cardFillet).toBe(true);
          const card = l.solid[1] as SolidRect;
          expect(card.x).toBe(G.stripW);
          const top = bodyTop(avail, l.bodyH, true) - G.flare;
          expect(top).toBeGreaterThanOrEqual(0);
          expect(top + l.winH).toBeLessThanOrEqual(avail);
        }
      }
    }
  });
});

it("keeps the context menu inside the card", () => {
  const at = placeMenu(330, 245, 184, 400, 340, 250);
  expect(at.x + 184).toBeLessThanOrEqual(340);
  expect(at.y).toBeGreaterThanOrEqual(0);
  expect(at.y + Math.min(400, at.maxH)).toBeLessThanOrEqual(250);
});

describe("left-edge sizer", () => {
  beforeEach(() => { vi.useFakeTimers(); vi.stubGlobal("window", { setTimeout, clearTimeout, matchMedia: () => ({ matches: false }) }); });
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

  const size = (card: boolean): Size => {
    const l = computeLayout("strip", 6, 700, card ? { items: 4, centerY: 200 } : null);
    return { w: l.winW, h: l.winH, y: 150, solid: l.solid, hit: l.hit };
  };
  const setup = () => {
    const applied: { name: string; shape: WindowShape }[] = [];
    const call = async (name: string, args: { shape: WindowShape }): Promise<null> => { applied.push({ name, shape: args.shape }); return null; };
    const sizer = createSizer({ kind: "mock", call, listen: async () => () => {} } as unknown as Backend, () => dockFrame(900));
    return { applied, sizer };
  };
  const shifted = (rects: readonly SolidRect[]): SolidRect[] => rects.map((r) => ({ ...r, y: r.y + 150 }));

  it("anchors the shape at x = 0 in a fixed frame", async () => {
    const { applied, sizer } = setup();
    await sizer.set(size(true), () => {});
    expect(applied.at(-1)?.name).toBe("set_shortcuts_window_shape");
    expect(applied.at(-1)?.shape).toEqual({ widthPx: 448, heightPx: 900, topPx: 0, solid: shifted(size(true).solid), hit: shifted(size(true).hit) });
  });

  it("covers to the right and above and below during a morph, while hit stays on the target", async () => {
    const { applied, sizer } = setup();
    await sizer.set(size(false), () => {});
    await sizer.set(size(true), () => {});
    const cover = applied.at(-1)!.shape;
    const to = size(true);
    expect(cover.solid).toEqual([{ x: 0, y: 150 - G.slack, w: to.w + G.slack, h: to.h + 2 * G.slack }]);
    expect(cover.hit).toEqual(shifted(to.hit));
    await vi.runAllTimersAsync();
    expect(applied.at(-1)?.shape.solid).toEqual(shifted(to.solid));
  });
});

describe("hover intent", () => {
  beforeEach(() => { vi.useFakeTimers(); vi.stubGlobal("window", { setTimeout, clearTimeout }); });
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

  const setup = () => {
    let open: string | undefined;
    const intent = createIntent({
      dispatch: (e) => { if (e.t === "ringEnter") open = e.key; },
      shown: () => open, focusInside: () => false, focusKey: () => undefined, openMs: () => 0,
    });
    intent.shell("strip");
    vi.advanceTimersByTime(1);
    intent.at("group:games", 40, 100);
    vi.advanceTimersByTime(100);
    return { intent, shown: () => open };
  };

  it("keeps the card while the pointer crosses another button on its way right to the card", () => {
    const { intent, shown } = setup();
    intent.at("group:tools", 60, 112);
    expect(shown()).toBe("group:games");
  });
  it("follows at once when the pointer moves down the strip", () => {
    const { intent, shown } = setup();
    intent.at("group:tools", 40, 156);
    expect(shown()).toBe("group:tools");
  });
});
