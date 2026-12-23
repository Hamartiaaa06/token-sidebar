import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Backend, WindowShape } from "../src/contract";
import { createSizer, dockFrame, type Size } from "../src/sidebar/sizer";

beforeEach(() => { vi.useFakeTimers(); vi.stubGlobal("window", { setTimeout, clearTimeout, matchMedia: () => ({ matches: false }) }); });
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

const FRAME = { w: 468, h: 800 };
const T = [{ x: 0, y: 0, w: 32, h: 92 }], S = [{ x: 0, y: 0, w: 80, h: 600 }], C = [{ x: 258, y: 0, w: 80, h: 600 }, { x: 0, y: 100, w: 258, h: 176 }];
const tab: Size = { w: 32, h: 92, y: 0, solid: T, hit: T };
const strip: Size = { w: 80, h: 600, y: 0, solid: S, hit: S };
const card: Size = { w: 338, h: 600, y: 0, solid: C, hit: C };
/** The same parts in the fixed window, where the shape sits at the right edge. */
const TAB = [{ x: 436, y: 0, w: 32, h: 92 }], STRIP = [{ x: 388, y: 0, w: 80, h: 600 }], CARD = [{ x: 388, y: 0, w: 80, h: 600 }, { x: 130, y: 100, w: 258, h: 176 }];

function setup() {
  const applied: WindowShape[] = [];
  const win = { failNext: false, hang: false };
  const call = async (_: string, args: { shape: WindowShape }): Promise<null> => {
    if (win.failNext) { win.failNext = false; throw "SetWindowPos failed"; }
    applied.push(args.shape);
    if (win.hang) return new Promise(() => {});
    return null;
  };
  return { win, applied, sizer: createSizer({ kind: "mock", call, listen: async () => () => {} } as unknown as Backend, () => FRAME) };
}

it("still opens when the window could not grow", async () => {
  const { win, sizer } = setup();
  await sizer.set(tab, () => {});
  win.failNext = true;
  const animate = vi.fn();
  await sizer.set(strip, animate);
  expect(animate).toHaveBeenCalled();
});

it("never resizes the window while the shape changes, so nothing jumps sideways", async () => {
  const { applied, sizer } = setup();
  for (const s of [tab, strip, card, strip, card, tab]) {
    await sizer.set(s, () => {});
    await vi.runAllTimersAsync();
  }
  expect(new Set(applied.map((a) => `${a.widthPx}x${a.heightPx}`))).toEqual(new Set(["468x800"]));
  expect(applied.every((a) => a.solid.length > 0)).toBe(true);
});

it("clips to the shape at the right edge, so clicks beside it reach the app behind", async () => {
  const { applied, sizer } = setup();
  await sizer.set(card, () => {});
  expect(applied.at(-1)?.solid).toEqual([{ x: 388, y: 0, w: 80, h: 600 }, { x: 130, y: 100, w: 258, h: 176 }]);
});

it("sends the final shape again after it failed, so no stale region keeps blocking clicks", async () => {
  const { win, applied, sizer } = setup();
  await sizer.set(strip, () => {});
  await sizer.set(tab, () => {});
  win.failNext = true;
  await vi.runAllTimersAsync();
  expect(applied.at(-1)?.solid).not.toEqual(TAB);
  await sizer.set(tab, () => {});
  expect(applied.at(-1)).toMatchObject({ widthPx: 468, heightPx: 800, solid: [{ x: 436, y: 0, w: 32, h: 92 }] });
});

it("the pointer counts as inside only over the target, never over the larger cover", async () => {
  const { applied, sizer } = setup();
  const settled = [[tab, TAB], [strip, STRIP], [card, CARD], [tab, TAB]] as const;
  for (const [s, hit] of settled) {
    await sizer.set(s, () => {});
    expect(applied.at(-1)?.hit).toEqual(hit);
    await vi.runAllTimersAsync();
    expect(applied.at(-1)).toMatchObject({ solid: hit, hit });
  }
});

it("starts at once when the window already covers the target, and still reports the new target", async () => {
  const { win, applied, sizer } = setup();
  await sizer.set(card, () => {});
  win.hang = true;
  const animate = vi.fn();
  void sizer.set(tab, animate);
  expect(animate).toHaveBeenCalledTimes(1);
  expect(applied.at(-1)).toMatchObject({ solid: CARD, hit: TAB });
});

it("reverses at once in the middle of a morph", async () => {
  const { sizer } = setup();
  await sizer.set(tab, () => {});
  await sizer.set(strip, () => {});
  await vi.advanceTimersByTimeAsync(60);
  for (const s of [tab, strip, tab]) {
    const animate = vi.fn();
    void sizer.set(s, animate);
    expect(animate).toHaveBeenCalledTimes(1);
  }
});

it("waits for the window when it does not cover the target yet, also when that growth is already on its way", async () => {
  const { win, sizer } = setup();
  await sizer.set(tab, () => {});
  win.hang = true;
  const animate = vi.fn();
  void sizer.set(card, animate);
  void sizer.set(strip, animate);
  await vi.advanceTimersByTimeAsync(10);
  expect(animate).not.toHaveBeenCalled();
});

it("fits the settings block and a card beside the strip, over the whole height of the work area", () => {
  const f = dockFrame(1040);
  expect(f.w).toBeGreaterThanOrEqual(440 + 28);
  expect(f.w).toBeGreaterThanOrEqual(80 + 258 + 28);
  expect(f.h).toBe(1040);
});

it("covers a morph above and below both shapes, while the pointer counts only over the target", async () => {
  const { applied, sizer } = setup();
  const low: Size = { w: 32, h: 92, y: 354, solid: T, hit: T };
  const tall: Size = { w: 80, h: 600, y: 100, solid: S, hit: S };
  const movedDown: Size = { ...tall, y: 150 };
  const morph = async (s: Size) => { await sizer.set(s, () => {}); return applied.at(-1)!; };
  const settle = async () => { await vi.runAllTimersAsync(); return applied.at(-1)!; };

  await morph(low);
  expect(applied.at(-1)).toMatchObject({ topPx: 0, solid: [{ x: 436, y: 354, w: 32, h: 92 }] });

  // Grows up and down: 28 of slack on the left, top and bottom.
  expect(await morph(tall)).toMatchObject({ topPx: 0, solid: [{ x: 360, y: 72, w: 108, h: 656 }], hit: [{ x: 388, y: 100, w: 80, h: 600 }] });
  expect((await settle()).solid).toEqual([{ x: 388, y: 100, w: 80, h: 600 }]);

  // Moves down: from the old top to the new bottom.
  expect(await morph(movedDown)).toMatchObject({ solid: [{ x: 360, y: 72, w: 108, h: 706 }], hit: [{ x: 388, y: 150, w: 80, h: 600 }] });
  await settle();

  // Shrinks: the old region stays until the morph lands.
  expect(await morph(low)).toMatchObject({ solid: [{ x: 388, y: 150, w: 80, h: 600 }], hit: [{ x: 436, y: 354, w: 32, h: 92 }] });
});

it("keeps the slack inside the window", async () => {
  const { applied, sizer } = setup();
  await sizer.set(tab, () => {});
  await sizer.set({ ...strip, h: 790, y: 5 }, () => {});
  expect(applied.at(-1)?.solid).toEqual([{ x: 360, y: 0, w: 108, h: 800 }]);
});

it("a card reopened while it closes gets room to overshoot, so its edge is not sliced", async () => {
  const { applied, sizer } = setup();
  await sizer.set(card, () => {});
  await vi.runAllTimersAsync();
  await sizer.set(strip, () => {});
  await vi.advanceTimersByTimeAsync(100);
  await sizer.set(card, () => {});
  const left = Math.min(...applied.at(-1)!.solid.map((r) => r.x));
  expect(left).toBeLessThan(CARD[1]!.x);
});
