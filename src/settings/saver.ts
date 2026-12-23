import type { Backend, Settings } from "../contract";

const same = (a: Settings, b: Settings): boolean => (Object.keys(a) as (keyof Settings)[]).every((k) => a[k] === b[k]);

/** The stored settings now and after every change. An event that beats the first read is the newer one. */
export async function followSettings(backend: Backend, receive: (s: Settings) => void): Promise<void> {
  let changed = false;
  await backend.listen("settings-changed", (s) => { changed = true; receive(s); });
  const first = await backend.call("get_settings", {});
  if (!changed) receive(first);
}

/** Saves one change at a time and always finishes on the last choice, however fast the switches are flipped. */
export function createSaver(initial: Settings, save: (s: Settings) => Promise<Settings>, onChange: (shown: Settings, error: unknown) => void) {
  let saved = initial;
  let shown = initial;
  let saving = false;

  async function run(): Promise<void> {
    if (saving) return;
    saving = true;
    let error: unknown = null;
    while (!same(shown, saved)) {
      const target = shown;
      error = null;
      try {
        saved = await save(target);
      } catch (e) {
        // A newer choice is still worth trying. Only a failure of the last one is reported.
        if (shown === target) error = e;
      }
      if (shown === target) shown = saved;
    }
    saving = false;
    onChange(shown, error);
  }

  return {
    get shown(): Settings { return shown; },
    async change(patch: Partial<Settings>): Promise<void> {
      shown = { ...shown, ...patch };
      onChange(shown, null);
      await run();
    },
    /** A value stored elsewhere. Ignored while saving, because it may be the echo of an older save. */
    receive(s: Settings): void {
      if (saving) return;
      saved = shown = s;
      onChange(shown, null);
    },
  };
}
export type Saver = ReturnType<typeof createSaver>;
