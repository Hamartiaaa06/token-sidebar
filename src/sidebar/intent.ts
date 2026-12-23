/**
 * Hover intent: pointer and focus facts go in, UiEvents come out. Every hover delay lives here.
 * No DOM, so it is tested with fake timers.
 */
import { MORPH_MS } from "./motion";
import type { Shell, UiEvent } from "./model";

/** How long the pointer must rest on a ring before its card opens. An open card follows the pointer without this wait. */
export const DWELL_MS = 80;
/** From the pointer leaving to the sidebar closing. */
export const LEAVE_MS = 80;
/** Time to cross a bare part of the strip between a ring and its card. */
const GRACE_MS = 200;
/** How long the tray's "Show" keeps the strip open without a pointer. */
const SHOW_MS = 5000;
/** A backend "inside" this soon after the page saw the pointer leave is an old report. */
const STALE_MS = LEAVE_MS + MORPH_MS;
/** Moving further than this (px) is passing over a ring, not resting on it. */
const REST_PX = 8;
/** An open card follows once the pointer is this far (px) into its move to another ring, so a wobble on the border does not flip it. */
const FOLLOW_PX = 4;

/** Where the pointer is: a ring's key, the open card, or null for any other part of the sidebar. */
export const CARD = "@card";
export type Spot = string | null;

export interface IntentDeps {
  dispatch(e: UiEvent): void;
  /** Key of the open card. */
  shown(): string | undefined;
  /** Keyboard focus is somewhere in the sidebar. */
  focusInside(): boolean;
  /** Key of the ring or card that has keyboard focus. */
  focusKey(): string | undefined;
  /** How long the strip takes to open. */
  openMs(): number;
}

export function createIntent({ dispatch, shown, focusInside, focusKey, openMs }: IntentDeps) {
  let inside = false;
  let spot: Spot = null;
  let last: { x: number; y: number } | null = null;
  /** The last point before the pointer came to this spot. */
  let door = { x: 0, y: 0 };
  /** Where the current rest began. */
  let rest = { x: 0, y: 0 };
  /** The strip has finished opening. */
  let ready = false;
  let leftAtMs = -Infinity;
  /** The backend saw the pointer outside and the page did not, so the page may repeat its old position. */
  let pageIsBehind = false;
  /** One timer decides what the pointer's spot does to the card, the other when the sidebar closes. */
  let cardTimer: number | undefined;
  let closeTimer: number | undefined;
  let openTimer: number | undefined;
  let openOnHover = true;
  let visible: Shell = "collapsed";
  let restingOnTab = false;
  let openingClick: { x: number; y: number; time: number } | undefined;
  /** Click mode: hovering a closed tab does nothing. */
  const waitsForClick = (): boolean => !openOnHover && !inside && visible === "collapsed";

  const cardIn = (ms: number, run: () => void): void => { window.clearTimeout(cardTimer); cardTimer = window.setTimeout(run, ms); };
  const show = (key: string): void => { window.clearTimeout(cardTimer); dispatch({ t: "ringEnter", key }); };
  /** The pointer holds no card any more. The focused ring's card, if any, takes its place. */
  const letGo = (): void => {
    const focused = focusKey(), open = shown();
    if (focused !== undefined) show(focused);
    else if (open !== undefined) dispatch({ t: "ringLeave", key: open });
  };
  const closeIn = (ms: number): void => {
    window.clearTimeout(closeTimer);
    closeTimer = window.setTimeout(() => {
      if (inside) return;
      if (focusInside()) letGo(); else dispatch({ t: "leave" });
    }, ms);
  };
  const enter = (): void => { inside = true; pageIsBehind = false; window.clearTimeout(closeTimer); dispatch({ t: "enter" }); };
  const exit = (): void => {
    if (!inside) return;
    inside = false;
    spot = null;
    window.clearTimeout(cardTimer);
    closeIn(LEAVE_MS);
  };
  const settle = (): void => {
    const open = shown();
    if (spot === null) cardIn(GRACE_MS, letGo);
    else if (spot === CARD || spot === open) { if (open !== undefined) show(open); }
    else {
      window.clearTimeout(cardTimer);
      const key = spot;
      if (ready) cardIn(DWELL_MS, () => show(key));
    }
  };

  return {
    /** The page saw the pointer at this spot. */
    at(to: Spot, x: number, y: number): void {
      if (pageIsBehind && last?.x === x && last.y === y) return;
      if (waitsForClick()) { restingOnTab = true; return; }
      if (to !== spot || !inside) door = inside && last ? last : { x, y };
      last = { x, y };
      if (!inside) enter();
      const open = shown();
      if (ready && open !== undefined && to !== null && to !== CARD && to !== open) {
        const dx = x - door.x, dy = y - door.y;
        const towardsCard = -dx > Math.abs(dy) / 2;
        if (Math.hypot(dx, dy) >= FOLLOW_PX && !towardsCard) { spot = to; rest = { x, y }; show(to); return; }
      }
      // Moving left with a card open is the way to the card, and it can cross the next ring.
      const passing = Math.hypot(x - rest.x, y - rest.y) > REST_PX || (shown() !== undefined && x < rest.x);
      if (to === spot && !(passing && to !== null && to !== CARD && to !== shown())) return;
      spot = to;
      rest = { x, y };
      settle();
    },
    /** The page saw the pointer leave. */
    leave(): void {
      restingOnTab = false;
      leftAtMs = Date.now();
      pageIsBehind = false;
      exit();
    },
    /** The backend's own look at the cursor, because WebView2 can miss enter and leave. It arrives a little late. */
    native(now: boolean): void {
      if (!now) { restingOnTab = false; pageIsBehind = inside; leftAtMs = -Infinity; exit(); }
      else if (waitsForClick() && Date.now() - leftAtMs > STALE_MS) restingOnTab = true;
      else if (!inside && !waitsForClick() && Date.now() - leftAtMs > STALE_MS) enter();
    },
    focusIn(key?: string): void {
      window.clearTimeout(closeTimer);
      dispatch({ t: "enter" });
      if (key !== undefined) show(key);
    },
    /** `stays`: focus moved to another part of the sidebar. */
    focusOut(stays: boolean): void {
      if (!inside && !stays) closeIn(LEAVE_MS);
      const open = shown();
      if (open !== undefined && spot !== CARD && spot !== open) cardIn(GRACE_MS, letGo);
    },
    /** A ring was pressed. False: it only appeared under the pointer while the strip was opening, so ignore the press. */
    press(key: string, byPointer: boolean): boolean {
      if (byPointer && !ready) return false;
      show(key);
      return true;
    },
    /** The visible shape starts to change to this. */
    shell(to: Shell): void {
      window.clearTimeout(openTimer);
      visible = to;
      restingOnTab = false;
      if (to === "collapsed") { inside = false; spot = null; openingClick = undefined; }
      ready = false;
      if (to === "strip") openTimer = window.setTimeout(() => { ready = true; if (spot !== null) settle(); }, openMs());
      else window.clearTimeout(cardTimer);
    },
    setOpenOnHover(on: boolean): void {
      openOnHover = on;
      if (on && restingOnTab) { restingOnTab = false; enter(); }
    },
    // Window coordinates change during expansion. Compare the two clicks on screen.
    suppressRepeat(e: Pick<MouseEvent, "screenX" | "screenY" | "detail">): boolean {
      const first = openingClick;
      if (!first || !e.detail) return false;
      openingClick = undefined;
      return Date.now() - first.time <= 500 && Math.hypot(e.screenX - first.x, e.screenY - first.y) <= REST_PX;
    },
    /** The tab or strip was clicked. Only click mode opens a closed tab this way. */
    clickTab(e?: MouseEvent): void {
      if (openOnHover || visible !== "collapsed") return;
      if (e) openingClick = { x: e.screenX, y: e.screenY, time: Date.now() };
      restingOnTab = false;
      leftAtMs = -Infinity;
      spot = null;
      enter();
    },
    /** The tray's "Show". */
    show(): void {
      dispatch({ t: "show" });
      closeIn(SHOW_MS);
    },
  };
}
