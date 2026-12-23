import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createIntent as createLeftIntent } from "../src/shortcuts/intent";
import { cardKey, initialUi as leftUi, MANAGE_KEY, reduce as leftReduce, type UiState as LeftState } from "../src/shortcuts/model";
import { CARD, createIntent } from "../src/sidebar/intent";
import { buildContent, cardTarget, initialUi, reduce, type UiState } from "../src/sidebar/model";

/** The strip takes this long to open in these tests. */
const OPEN = 200;
const FIVE = "provider:claude", WEEK = "provider:gemini";
const content = buildContent(null, null, 0, 2000);

beforeEach(() => { vi.useFakeTimers(); vi.stubGlobal("window", { setTimeout, clearTimeout }); });
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });
const wait = (ms: number): void => { vi.advanceTimersByTime(ms); };

/** The real intent and the real reducer, without a page. `see()` is what the user sees. */
function sidebar() {
  let ui: UiState = initialUi;
  const seen: string[] = [];
  let last = "collapsed";
  const focus: { inside: boolean; key: string | undefined } = { inside: false, key: undefined };
  const shown = (): string | undefined => cardTarget(ui, content)?.key;
  const see = (): string => (ui.shell === "strip" ? shown() ?? "strip" : ui.shell);
  const intent = createIntent({
    dispatch(e) {
      const before = ui.shell;
      ui = reduce(ui, e);
      if (see() !== last) seen.push(last = see());
      if (ui.shell !== before) intent.shell(ui.shell);
    },
    shown, focusInside: () => focus.inside, focusKey: () => focus.key, openMs: () => OPEN,
  });
  return { intent, focus, see, seen, dispatch: (key: string) => { ui = reduce(ui, { t: "pin", key }); } };
}
/** The strip is open and the card of `key` too, with the pointer resting on its ring. */
function opened(key = FIVE) {
  const s = sidebar();
  s.intent.at(key, 60, 40);
  wait(OPEN + 200);
  expect(s.see()).toBe(key);
  s.seen.length = 0;
  return s;
}

describe("the tab", () => {
  it("a flick over it never opens a card", () => {
    const { intent, seen, see } = sidebar();
    intent.at(null, 70, 40); wait(10);
    intent.at(FIVE, 60, 40); wait(30);
    intent.leave(); wait(2000);
    expect(seen).toEqual(["strip", "collapsed"]);
    expect(see()).toBe("collapsed");
  });
  it("a pointer resting where a ring appears gets the card only after the strip is open, plus the dwell", () => {
    const { intent, see } = sidebar();
    intent.at(FIVE, 60, 40);
    wait(OPEN + 70); expect(see()).toBe("strip");
    wait(20); expect(see()).toBe(FIVE);
  });
  it("a press while the strip opens pins nothing, a key press does", () => {
    const { intent } = sidebar();
    intent.at(FIVE, 60, 40); wait(50);
    expect(intent.press(FIVE, true)).toBe(false);
    expect(intent.press(FIVE, false)).toBe(true);
    wait(OPEN);
    expect(intent.press(FIVE, true)).toBe(true);
  });
});

describe("dwell", () => {
  it("opens the card after a brief rest", () => {
    const { intent, see } = sidebar();
    intent.at(null, 70, 5); wait(OPEN);
    intent.at(WEEK, 60, 120);
    wait(70); expect(see()).toBe("strip");
    wait(20); expect(see()).toBe(WEEK);
  });
  it("leaving first cancels it", () => {
    const { intent, seen } = sidebar();
    intent.at(null, 70, 5); wait(OPEN);
    intent.at(WEEK, 60, 120); wait(70);
    intent.leave(); wait(2000);
    expect(seen).toEqual(["strip", "collapsed"]);
  });
  it("the sidebar closes about 80 ms after the pointer leaves", () => {
    const { intent, see } = opened();
    intent.leave();
    wait(70); expect(see()).toBe(FIVE);
    wait(20); expect(see()).toBe("collapsed");
  });
  it("coming straight back keeps it open", () => {
    const { intent, seen } = opened();
    intent.leave(); wait(60);
    intent.at(FIVE, 61, 40); wait(1000);
    expect(seen).toEqual([]);
  });
});

describe("from ring to ring", () => {
  it("an open card follows the pointer at once, there and back", () => {
    const { intent, see, seen } = opened();
    intent.at(FIVE, 60, 94); intent.at(WEEK, 58, 104);
    expect(see()).toBe(WEEK);
    intent.at(WEEK, 60, 120); intent.at(FIVE, 61, 90);
    expect(see()).toBe(FIVE);
    wait(1000);
    expect(seen).toEqual([WEEK, FIVE]);
  });
  it("a slow move follows a few pixels past the border, without a rest", () => {
    const { intent, see } = opened();
    for (let y = 90; y <= 100; y++) { intent.at(y < 96 ? FIVE : WEEK, 60, y); wait(10); }
    expect(see()).toBe(WEEK);
  });
  it("does not open a first card without a rest", () => {
    const { intent, see } = sidebar();
    intent.at(null, 60, 300); wait(OPEN + 50);
    intent.at(FIVE, 60, 60); wait(70);
    expect(see()).toBe("strip");
  });
  it("jitter near the border does not flip the card back and forth", () => {
    const { intent, seen } = opened();
    intent.at(FIVE, 60, 94);
    for (let i = 0; i < 20; i++) { intent.at(i % 2 ? FIVE : WEEK, 60, 96 - (i % 2)); wait(30); }
    intent.at(FIVE, 60, 90); wait(500);
    expect(seen).toEqual([]);
  });
  it("a slow diagonal across the next ring to the card keeps the card", () => {
    const { intent, seen } = opened();
    intent.at(FIVE, 62, 95);
    for (let x = 60; x > 2; x -= 2) { intent.at(WEEK, x, 96 + (60 - x) / 2); wait(16); }
    intent.at(CARD, 0, 116); wait(1000);
    expect(seen).toEqual([]);
  });
  it("crossing a bare part of the strip keeps the card, resting there closes it", () => {
    const { intent, seen } = opened();
    intent.at(null, 60, 98); wait(100);
    intent.at(CARD, 0, 98); wait(1000);
    expect(seen).toEqual([]);
    intent.at(null, 60, 98); wait(1000);
    expect(seen).toEqual(["strip"]);
  });
  it("a pinned card comes back when the pointer leaves the other ring", () => {
    const s = opened();
    s.dispatch(FIVE);
    s.intent.at(WEEK, 60, 120); wait(100);
    expect(s.see()).toBe(WEEK);
    s.intent.leave(); wait(100);
    expect(s.see()).toBe(FIVE);
  });
});

describe("the backend's pointer reports", () => {
  it("close the sidebar when the page missed the leave", () => {
    const { intent, see } = opened();
    intent.native(false); wait(100);
    expect(see()).toBe("collapsed");
  });
  it("open it when the page missed the enter", () => {
    const { intent, see } = sidebar();
    intent.native(true);
    expect(see()).toBe("strip");
  });
  it("a late true does not reopen or hold it after the pointer left", () => {
    for (const late of [5, 60, 120, 250]) {
      const { intent, see } = opened();
      intent.leave(); wait(late);
      intent.native(true); wait(300);
      expect(see()).toBe("collapsed");
    }
  });
  it("a true after the backend saw the pointer outside is a real return", () => {
    const { intent, see } = opened();
    intent.leave(); wait(30);
    intent.native(false); wait(60);
    intent.native(true);
    expect(see()).toBe("strip");
  });
  it("the page repeating an old position after a missed leave does not reopen it, a real move does", () => {
    const { intent, see } = opened();
    intent.native(false); wait(100);
    intent.at(null, 60, 40); wait(500);
    expect(see()).toBe("collapsed");
    intent.at(null, 60, 41);
    expect(see()).toBe("strip");
  });
});

describe("keyboard and tray", () => {
  it("focus opens a card at once and holds it after the pointer leaves", () => {
    const { intent, focus, see } = sidebar();
    intent.at(null, 70, 5); wait(OPEN);
    Object.assign(focus, { inside: true, key: WEEK });
    intent.focusIn(WEEK);
    expect(see()).toBe(WEEK);
    intent.leave(); wait(1000);
    expect(see()).toBe(WEEK);
    Object.assign(focus, { inside: false, key: undefined });
    intent.focusOut(false); wait(1000);
    expect(see()).toBe("collapsed");
  });
  it("the focused ring's card returns after the pointer visits another ring", () => {
    const { intent, focus, see } = opened();
    Object.assign(focus, { inside: true, key: FIVE });
    intent.focusIn(FIVE);
    intent.at(WEEK, 60, 120); wait(100);
    expect(see()).toBe(WEEK);
    intent.leave(); wait(1000);
    expect(see()).toBe(FIVE);
  });
  it("a card opened by focus closes when focus moves on, wherever the pointer rests", () => {
    const { intent, focus, see } = opened(WEEK);
    Object.assign(focus, { inside: true, key: FIVE });
    intent.focusIn(FIVE);
    expect(see()).toBe(FIVE);
    focus.key = undefined;
    intent.focusOut(true); intent.focusIn(); wait(1000);
    expect(see()).toBe("strip");
  });
  it("the tray shows the strip for five seconds, or for as long as the pointer stays", () => {
    const { intent, see } = sidebar();
    intent.show(); wait(4900); expect(see()).toBe("strip");
    wait(200); expect(see()).toBe("collapsed");
    intent.show(); wait(1000);
    intent.at(null, 70, 5); wait(9000);
    expect(see()).toBe("strip");
  });
});

it("coming back to the very same pixel opens it again, also when the backend saw the leave first", () => {
  const { intent, see } = opened();
  intent.native(false); wait(5); intent.leave(); wait(150);
  intent.at(null, 60, 40); wait(1000);
  expect(see()).toBe("strip");
});

it("a repeated backend `false` closes it when the page only saw an old move and never the leave", () => {
  const { intent, see } = opened();
  intent.native(false); wait(5); intent.at(null, 55, 43); wait(250);
  intent.native(false); wait(200);
  expect(see()).toBe("collapsed");
});

describe("click to open", () => {
  function clickMode() {
    const s = sidebar();
    s.intent.setOpenOnHover(false);
    return s;
  }
  function clickedOpen() {
    const s = clickMode();
    s.intent.clickTab();
    wait(OPEN);
    return s;
  }

  it("hovering the closed tab does not open it, from the page or the backend", () => {
    const { intent, see, seen } = clickMode();
    intent.at(null, 70, 40); wait(500);
    intent.native(true); wait(500);
    intent.at(null, 71, 41); wait(500);
    expect(see()).toBe("collapsed");
    expect(seen).toEqual([]);
  });
  it("a click opens it, and it stays open while the pointer is on it", () => {
    const { intent, see } = clickMode();
    intent.at(null, 70, 40);
    intent.clickTab(); wait(9000);
    expect(see()).toBe("strip");
  });
  it("the click that opens it presses nothing, nor does a second one while the strip opens", () => {
    const { intent, see } = clickMode();
    intent.clickTab();
    expect(intent.press(FIVE, true)).toBe(false);
    wait(OPEN);
    expect(see()).toBe("strip");
  });
  it("once open, rings show cards and leaving closes it, after which hovering does nothing again", () => {
    const { intent, see } = clickedOpen();
    intent.at(FIVE, 60, 40); wait(100);
    expect(see()).toBe(FIVE);
    intent.at(WEEK, 60, 120); wait(100);
    expect(see()).toBe(WEEK);
    intent.leave(); wait(100);
    expect(see()).toBe("collapsed");
    intent.at(null, 70, 40); wait(1000);
    expect(see()).toBe("collapsed");
  });
  it("the backend's leave closes it too", () => {
    const { intent, see } = clickedOpen();
    intent.native(false); wait(100);
    expect(see()).toBe("collapsed");
  });
  it("coming straight back before it closes keeps it open", () => {
    const { intent, see } = clickedOpen();
    intent.leave(); wait(60);
    intent.at(null, 70, 40); wait(1000);
    expect(see()).toBe("strip");
  });
  it("turning hover back on restores opening by hover", () => {
    const { intent, see } = clickMode();
    intent.at(null, 70, 40);
    intent.setOpenOnHover(true);

    expect(see()).toBe("strip");
  });
  it("uses a native-only rest but forgets it after leave", () => {
    const { intent, see } = clickMode();
    intent.native(true); intent.leave(); intent.native(true);
    intent.setOpenOnHover(true);
    expect(see()).toBe("collapsed");
    intent.setOpenOnHover(false); intent.native(false); intent.native(true);
    intent.setOpenOnHover(true);
    expect(see()).toBe("strip");
    intent.setOpenOnHover(false);
    expect(see()).toBe("strip");
  });
  it("blocks a second click over new controls even after expansion", () => {
    const { intent } = clickMode();
    const event = { screenX: 10, screenY: 100, detail: 1 };
    intent.clickTab(event as MouseEvent); wait(OPEN + 30);
    expect(intent.suppressRepeat({ ...event, detail: 0 })).toBe(false);
    expect(intent.suppressRepeat(event)).toBe(true);
    expect(intent.suppressRepeat(event)).toBe(false);
  });
  it("the left sidebar behaves the same", () => {
    let ui: LeftState = leftUi;
    const intent = createLeftIntent({
      dispatch(e) { const before = ui.shell; ui = leftReduce(ui, e); if (ui.shell !== before) intent.shell(ui.shell); },
      shown: () => cardKey(ui) ?? undefined, focusInside: () => false, focusKey: () => undefined, openMs: () => OPEN,
    });
    intent.setOpenOnHover(false);
    intent.at(null, 10, 40); intent.native(true);
    expect(ui.shell).toBe("collapsed");
    intent.clickTab();
    expect(ui.shell).toBe("strip");
    expect(intent.press(MANAGE_KEY, true)).toBe(false);
    intent.leave(); wait(100);
    expect(ui.shell).toBe("collapsed");
  });
});
