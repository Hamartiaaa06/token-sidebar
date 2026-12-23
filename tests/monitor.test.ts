import { describe, expect, it } from "vitest";
import type { AgentsSnapshot } from "../src/contract";
import { createMockBackend } from "../src/mock";
import { elapsedText, headline, monitorSize, providerKey } from "../src/monitor/model";

const snapshot = (): Promise<AgentsSnapshot> => createMockBackend().call("get_agents", {});
const none = async (): Promise<AgentsSnapshot> => ({ ...(await snapshot()), active: [], workingCount: 0, needsInputCount: 0 });

describe("headline", () => {
  it("counts working agents and shows one pip per provider", async () => {
    const s = await snapshot();
    expect(headline(s)).toEqual({ dot: "working", text: "2 working", providers: ["Claude", "Gemini", "GPT Astra"] });
  });
  it("puts a question for the user ahead of the working count", async () => {
    const s = await snapshot();
    expect(headline({ ...s, needsInputCount: 1 })).toMatchObject({ dot: "input", text: "1 needs input" });
    expect(headline({ ...s, needsInputCount: 2 })).toMatchObject({ text: "2 need input" });
  });
  it("says waiting when nothing works but something is open, and idle when nothing is", async () => {
    const s = await snapshot();
    const waiting = { ...s, workingCount: 0, active: s.active.filter((a) => a.status === "waiting") };
    expect(headline(waiting)).toMatchObject({ dot: "idle", text: "1 waiting" });
    expect(headline(await none())).toEqual({ dot: "idle", text: "All idle", providers: [] });
    expect(headline(null)).toMatchObject({ dot: "idle", text: "Loading…" });
  });
});

describe("elapsed timer", () => {
  it.each([[0, "0s"], [59_999, "59s"], [84_000, "1m 24s"], [3_600_000, "1h 0m"], [7_530_000, "2h 5m"], [-5_000, "0s"]])("%d ms reads %s", (ms, text) => {
    expect(elapsedText(1_000_000, 1_000_000 + ms)).toBe(text);
  });
});

describe("window size", () => {
  it("is the pill when collapsed, whatever the content", () => {
    expect(monitorSize(true, 900)).toEqual({ widthPx: 176, heightPx: 40 });
  });
  it("keeps the user's size when expanded and still shrinks to the pill", () => {
    const custom = { widthPx: 500, heightPx: 620 };
    expect(monitorSize(false, 900, custom)).toEqual(custom);
    expect(monitorSize(true, 900, custom)).toEqual({ widthPx: 176, heightPx: 40 });
  });
  it("follows the content when expanded, up to 440", () => {
    expect(monitorSize(false, 211.3)).toEqual({ widthPx: 320, heightPx: 212 });
    expect(monitorSize(false, 900)).toEqual({ widthPx: 320, heightPx: 440 });
  });
});

describe("provider badges", () => {
  it("gives each provider its own colour class", () => {
    expect([providerKey.Claude, providerKey.Gemini, providerKey["GPT Astra"], providerKey.CLI]).toEqual(["claude", "gemini", "astra", "cli"]);
  });
});
