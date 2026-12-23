/**
 * The right sidebar's hover intent, mirrored: our card opens to the right of the strip, so "towards the card" is +x.
 * Feeding it -x gets the same dwell, glide and diagonal-safe behaviour from one implementation.
 */
import { createIntent as createRightIntent, type IntentDeps } from "../sidebar/intent";
import type { UiEvent } from "./model";

export { CARD, type Spot } from "../sidebar/intent";

export function createIntent(deps: Omit<IntentDeps, "dispatch"> & { dispatch(e: UiEvent): void }) {
  // The intent never reports the right sidebar's settings window.
  const intent = createRightIntent({ ...deps, dispatch: (e) => { if (e.t !== "settings") deps.dispatch(e); } });
  return { ...intent, at: (to: string | null, x: number, y: number): void => intent.at(to, -x, y) };
}
