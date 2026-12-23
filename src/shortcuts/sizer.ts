/**
 * The right sidebar's sizer, mirrored to the left edge (x = 0). Shapes go in flipped and the region comes out
 * flipped back, so the cover, slack and settle rules stay in one place.
 */
import type { Backend, SolidRect, WindowShape } from "../contract";
import { createSizer as createRightSizer, type Frame, type Size } from "../sidebar/sizer";
import { G } from "./model";

export { availHeight, type Frame, type Size } from "../sidebar/sizer";

const flip = (rects: readonly SolidRect[], width: number): SolidRect[] => rects.map((r) => ({ ...r, x: width - r.x - r.w }));

export function createSizer(backend: Backend, frame: () => Frame) {
  const mirrored = {
    kind: backend.kind,
    call: (_: string, { shape }: { shape: WindowShape }) =>
      backend.call("set_shortcuts_window_shape", { shape: { ...shape, solid: flip(shape.solid, shape.widthPx), hit: flip(shape.hit, shape.widthPx) } }),
  } as unknown as Backend;
  const sizer = createRightSizer(mirrored, frame);
  return {
    set: (s: Size, animate: () => void): Promise<void> => sizer.set({ ...s, solid: flip(s.solid, s.w), hit: flip(s.hit, s.w) }, animate),
  };
}

/** Wide enough for the strip, a flyout card and the spring's overshoot, and as tall as the work area. */
export function dockFrame(avail: number): Frame {
  return { w: G.stripW + G.cardW + G.slack, h: avail };
}
