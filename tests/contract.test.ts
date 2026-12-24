import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { createMockBackend } from "../src/mock";
import { AgentSourceSchema, AgentStatusSchema, commandResultSchemas, fixtureSchemas } from "../src/contract";

const fixture = JSON.parse(readFileSync(new URL("../fixtures/contract.json", import.meta.url), "utf8")) as Record<string, unknown>;

describe("shared fixture", () => {
  it("has exactly the expected sections", () => {
    expect(Object.keys(fixture).sort()).toEqual(Object.keys(fixtureSchemas).sort());
  });
  for (const [name, schema] of Object.entries(fixtureSchemas)) {
    it(`parses ${name} strictly`, () => {
      expect(() => schema.parse(fixture[name])).not.toThrow();
    });
  }
  it("covers every limit and connection variant", () => {
    expect(fixtureSchemas.limitWindows.parse(fixture["limitWindows"]).map((w) => w.kind)).toEqual(["unknown", "known", "reset"]);
    expect(fixtureSchemas.connections.parse(fixture["connections"]).map((c) => c.kind)).toEqual(["notConnected", "connected", "otherStatusLine", "unreadable"]);
  });
  it("requires openOnHover in settings", () => {
    expect(() => fixtureSchemas.settings.parse({ alertsEnabled: true, startWithWindows: false })).toThrow();
  });
  it.each(["showAgentMonitor", "monitorInBackground"])("requires %s in settings", (key) => {
    expect(() => fixtureSchemas.settings.parse({ ...fixtureSchemas.settings.parse(fixture["settings"]), [key]: undefined })).toThrow();
  });
  it("requires the card size in monitorState, which may be null", () => {
    const state = { x: 1, y: 2, collapsed: false };
    expect(() => fixtureSchemas.monitorState.parse(state)).toThrow();
    expect(() => fixtureSchemas.monitorState.parse({ ...state, widthPx: null, heightPx: null })).not.toThrow();
  });
  it("covers every agent status and source", () => {
    const { active, recent } = fixtureSchemas.agentsSnapshot.parse(fixture["agentsSnapshot"]);
    const all = [...active, ...recent];
    expect([...new Set(all.map((a) => a.status))].sort()).toEqual([...AgentStatusSchema.options].sort());
    expect([...new Set(all.map((a) => a.source))].sort()).toEqual([...AgentSourceSchema.options].sort());
  });
  it("covers every shortcut kind and source", () => {
    const { items } = fixtureSchemas.shortcutsState.parse(fixture["shortcutsState"]);
    expect(items.map((s) => s.kind)).toEqual(["app", "folder", "file"]);
    expect(items.map((s) => s.source)).toEqual(["desktop", "publicDesktop", "vault"]);
  });
  it("rejects unknown keys", () => {
    expect(() => fixtureSchemas.snapshot.parse({ ...(fixture["snapshot"] as object), extra: 1 })).toThrow();
    expect(() => fixtureSchemas.shortcutsConfig.parse({ ...(fixture["shortcutsConfig"] as object), extra: 1 })).toThrow();
  });
});

describe("mock backend honours the contract", () => {
  it("every command result parses", async () => {
    const b = createMockBackend();
    commandResultSchemas.get_snapshot.parse(await b.call("get_snapshot", {}));
    expect(commandResultSchemas.get_settings.parse(await b.call("get_settings", {})).openOnHover).toBe(true);
    commandResultSchemas.disconnect_usage.parse(await b.call("disconnect_usage", {}));
    commandResultSchemas.connect_usage.parse(await b.call("connect_usage", {}));
    commandResultSchemas.open_project.parse(await b.call("open_project", { projectKey: "x" }));
    commandResultSchemas.set_shortcuts_window_shape.parse(await b.call("set_shortcuts_window_shape", { shape: fixtureSchemas.windowShape.parse(fixture["windowShape"]) }));
    commandResultSchemas.get_shortcuts.parse(await b.call("get_shortcuts", {}));
    commandResultSchemas.launch_shortcut.parse(await b.call("launch_shortcut", { path: "x" }));
    commandResultSchemas.open_shortcut_location.parse(await b.call("open_shortcut_location", { path: "x" }));
    commandResultSchemas.save_shortcuts_config.parse(await b.call("save_shortcuts_config", { config: fixtureSchemas.shortcutsConfig.parse(fixture["shortcutsConfig"]) }));
    commandResultSchemas.tidy_desktop.parse(await b.call("tidy_desktop", {}));
    commandResultSchemas.restore_desktop.parse(await b.call("restore_desktop", {}));
    commandResultSchemas.get_agents.parse(await b.call("get_agents", {}));
    commandResultSchemas.set_monitor_size.parse(await b.call("set_monitor_size", { widthPx: 320, heightPx: 260 }));
    commandResultSchemas.save_monitor_state.parse(await b.call("save_monitor_state", { x: null, y: null, collapsed: false, widthPx: 500, heightPx: 620 }));
    expect(commandResultSchemas.get_monitor_state.parse(await b.call("get_monitor_state", {}))).toMatchObject({ collapsed: false, widthPx: 500, heightPx: 620 });
    await b.call("save_monitor_state", { x: null, y: null, collapsed: false, widthPx: null, heightPx: null });
    expect(commandResultSchemas.get_monitor_state.parse(await b.call("get_monitor_state", {}))).toMatchObject({ widthPx: null, heightPx: null });
    commandResultSchemas.begin_monitor_resize.parse(await b.call("begin_monitor_resize", { edge: "se" }));
    commandResultSchemas.update_monitor_resize.parse(await b.call("update_monitor_resize", {}));
    commandResultSchemas.end_monitor_resize.parse(await b.call("end_monitor_resize", {}));
    commandResultSchemas.start_monitor_drag.parse(await b.call("start_monitor_drag", {}));
  });
});

describe("provider limits", () => {
  const limits = (): { providers: { id: string }[] } => structuredClone((fixture["snapshot"] as { limits: { providers: { id: string }[] } }).limits);
  it("lists Claude, Gemini and GPT Astra, from the fixture and the mock", async () => {
    const ids = ["claude", "gemini", "codex"];
    expect(limits().providers.map((p) => p.id)).toEqual(ids);
    const snapshot = commandResultSchemas.get_snapshot.parse(await createMockBackend().call("get_snapshot", {}));
    expect(snapshot.limits.providers.map((p) => p.id)).toEqual(ids);
  });
  it("rejects a missing or unknown provider", () => {
    const snapshot = fixture["snapshot"] as object;
    const three = limits();
    for (const providers of [three.providers.slice(1), three.providers.map((p) => ({ ...p, id: "cursor" }))]) {
      expect(() => fixtureSchemas.snapshot.parse({ ...snapshot, limits: { ...three, providers } })).toThrow();
    }
  });
});
