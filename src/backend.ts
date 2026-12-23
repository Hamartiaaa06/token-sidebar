import type { Backend, CommandName, EventName } from "./contract";
import { commandResultSchemas } from "./contract";

const insideTauri = (): boolean => "__TAURI_INTERNALS__" in window;

async function createTauriBackend(): Promise<Backend> {
  const { invoke } = await import("@tauri-apps/api/core");
  const { listen } = await import("@tauri-apps/api/event");
  return {
    kind: "tauri",
    async call(name: CommandName, args) {
      const raw = await invoke(name, args as Record<string, unknown>);
      // Parse at the boundary so a drifted backend fails loudly here, not deep in the UI.
      return commandResultSchemas[name].parse(raw) as never;
    },
    async listen(name: EventName, cb) {
      return listen(name, (e) => cb(e.payload as never));
    },
  };
}

/** Real backend inside Tauri, otherwise the mock so the UI runs in a plain browser. */
export async function createBackend(): Promise<Backend> {
  if (insideTauri()) return createTauriBackend();
  const { createMockBackend } = await import("./mock");
  return createMockBackend();
}
