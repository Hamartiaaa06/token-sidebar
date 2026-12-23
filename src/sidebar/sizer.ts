import type { Backend, SolidRect } from "../contract";
import { G } from "./model";
import { morphMs } from "./motion";

type Rects = readonly SolidRect[];
/** A shape `w` by `h` at the right edge, `y` below the window's top. `solid` and `hit` are relative to the shape. */
export interface Size { readonly w: number; readonly h: number; readonly y: number; readonly solid: Rects; readonly hit: Rects }
/** The OS window's fixed size. Only its clickable region follows the visible shape. */
export interface Frame { readonly w: number; readonly h: number }

/** Time for the last frames of a morph to land before the region tightens around the shape. */
const SETTLE_MS = 80;

/** What the backend was told. `solid` and `hit` are relative to the window. */
interface Region extends Frame { readonly solid: Rects; readonly hit: Rects }
/** The part of the window a shape needs: `w` wide from the right edge, from `top` to `bottom`. */
interface Reach { readonly w: number; readonly top: number; readonly bottom: number }

const reachOf = (s: Size): Reach => ({ w: s.w, top: s.y, bottom: s.y + s.h });
const union = (a: Reach, b: Reach): Reach => ({ w: Math.max(a.w, b.w), top: Math.min(a.top, b.top), bottom: Math.max(a.bottom, b.bottom) });

const same = (a: Region, b: Region): boolean => JSON.stringify(a) === JSON.stringify(b);
const within = (r: SolidRect, o: SolidRect): boolean => r.x >= o.x && r.y >= o.y && r.x + r.w <= o.x + o.w && r.y + r.h <= o.y + o.h;
/** The window already shows everything in `to`. */
const covers = (from: Region, to: Region): boolean =>
  from.w === to.w && from.h === to.h && to.solid.every((r) => from.solid.some((o) => within(r, o)));

/**
 * Keeps the OS window still and clips it to the visible shape.
 * Resizing the window on every hover drew one frame of the old picture shifted sideways (WebView2 relays out a frame
 * after the window moves). So the window keeps one size and place, and only its region changes.
 * A shape that grows first gets a region that covers both shapes plus slack, so the animation is never clipped.
 * The pointer counts as inside only over `hit`, which is always the new shape.
 */
export function createSizer(backend: Backend, frame: () => Frame) {
  /** The last region sent, and the last one the window is known to have. Null: unknown. */
  let sent: Region | null = null;
  let applied: Region | null = null;
  let sending: Promise<void> = Promise.resolve();
  /** Largest shape since the region last settled. Without it, every change during a morph would add slack again. */
  let reach: Reach = { w: 0, top: 0, bottom: 0 };
  let seq = 0;
  let timer: number | undefined;

  /** Places a shape at the window's right edge, `y` below its top. */
  const region = (s: Size): Region => {
    const f = frame();
    const w = Math.round(Math.max(f.w, s.w)), h = Math.round(Math.max(f.h, s.y + s.h));
    const place = (rects: Rects): Rects => rects.map((r) => ({ x: Math.round(r.x + w - s.w), y: Math.round(r.y + s.y), w: Math.round(r.w), h: Math.round(r.h) }));
    return { w, h, solid: place(s.solid), hit: place(s.hit) };
  };

  const send = (r: Region): Promise<void> => {
    if (sent && same(sent, r)) return sending;
    sent = r;
    const shape = { widthPx: r.w, heightPx: r.h, topPx: 0, solid: [...r.solid], hit: [...r.hit] };
    sending = backend.call("set_window_shape", { shape }).then(
      () => { applied = r; },
      // The window kept its old shape. Forget this one, so the next update sends it again.
      () => { if (sent === r) sent = applied = null; },
    );
    return sending;
  };

  return {
    /** `animate` runs the visible change, once the region is big enough. It runs before `set` returns if the region already is. */
    async set(target: Size, animate: () => void): Promise<void> {
      const mine = ++seq;
      window.clearTimeout(timer);
      const moving = timer !== undefined;
      const to = region(target);
      if (sent === null) {
        reach = reachOf(target);
        await send(to);
        if (mine === seq) animate();
        return;
      }
      reach = union(reach, reachOf(target));
      // The spring overshoots to the left, and both up and down.
      const slack = morphMs() === 0 ? 0 : G.slack;
      const w = Math.min(to.w, reach.w + slack), top = Math.max(0, reach.top - slack), bottom = Math.min(to.h, reach.bottom + slack);
      const cover: Region = { ...to, solid: [{ x: to.w - w, y: top, w, h: bottom - top }] };
      // A shape caught mid-morph can still grow past `to`, so it needs the slack too.
      if (covers(sent, moving ? cover : to)) {
        const wait = applied === null || !covers(applied, to);
        const done = send({ ...to, solid: sent.solid });
        if (wait) await done;
      } else {
        await send(cover);
      }
      if (mine !== seq) return;
      animate();
      timer = window.setTimeout(() => { timer = undefined; reach = reachOf(target); void send(to); }, morphMs() + SETTLE_MS);
    },
  };
}

export const availHeight = (): number => window.screen.availHeight || 1000;

/** Wide enough for the settings block or a card beside the strip, and as tall as the work area. */
export function dockFrame(avail: number): Frame {
  return { w: Math.max(G.settingsW, G.stripW + G.cardW) + G.slack, h: avail };
}
