import { describe, expect, it } from "vitest";

import type { AgentDescriptor } from "./generated/AgentDescriptor";
import { LAUNCH_CHOICES_KEY, launchSelection, readLaunchChoices, rememberLaunchChoice } from "./launchChoices";

function store(initial: Record<string, string> = {}) {
  const items = new Map(Object.entries(initial));
  return { getItem: (key: string) => items.get(key) ?? null, setItem: (key: string, value: string) => { items.set(key, value); } };
}
const antigravity = {
  id: "antigravity", name: "Antigravity", available: true, capabilities: ["model_selection", "reasoning_effort"], models: [], reasoningEfforts: [],
  transports: [{ id: "antigravity_server", name: "server", available: true, preferred: true, capabilities: [], models: ["Gemini (High)", "Claude (Thinking)"], reasoningEfforts: ["low", "high"],
    modelReasoningEfforts: [{ model: "Gemini (High)", efforts: ["low", "high"] }, { model: "Claude (Thinking)", efforts: [] }], description: "" }],
} as unknown as AgentDescriptor;

describe("launch choices", () => {
  it("gives an Agent its own route and the model and effort it last began with", () => {
    expect(launchSelection(antigravity, { model: "Gemini (High)", reasoningEffort: "high" })).toEqual({ transport: "antigravity_server", model: "Gemini (High)", reasoningEffort: "high" });
    expect(launchSelection(antigravity, undefined)).toEqual({ transport: "antigravity_server", model: "", reasoningEffort: "" });
  });

  it("drops a remembered model the Agent no longer lists, and an effort its model does not take", () => {
    expect(launchSelection(antigravity, { model: "gpt-5.6", reasoningEffort: "high" })).toEqual({ transport: "antigravity_server", model: "", reasoningEffort: "" });
    expect(launchSelection(antigravity, { model: "Claude (Thinking)", reasoningEffort: "high" })).toEqual({ transport: "antigravity_server", model: "Claude (Thinking)", reasoningEffort: "" });
  });

  // Contributor is Muse Code's start switch: a twin remembered from before is not chosen by itself.
  it("starts a remembered Muse Code Contributor twin as its plain model", () => {
    const muse = { id: "muse", name: "Muse Code", available: true, capabilities: [], models: [], reasoningEfforts: [],
      transports: [{ id: "msp", name: "Muse session protocol", available: true, preferred: true, description: "", models: [], reasoningEfforts: [], capabilities: [] }] } as unknown as AgentDescriptor;
    expect(launchSelection(muse, { model: "muse-spark-1.2-contributor" }).model).toBe("muse-spark-1.2");
    expect(launchSelection(muse, { model: "muse-spark-1.2" }).model).toBe("muse-spark-1.2");
  });

  it("remembers each Agent apart, and reads nothing it cannot use", () => {
    const kept = store({ [LAUNCH_CHOICES_KEY]: "not json" });
    expect(readLaunchChoices(kept)).toEqual({});
    rememberLaunchChoice("antigravity", { model: "Gemini (High)", reasoningEffort: "high" }, kept);
    rememberLaunchChoice("codex", { model: "", reasoningEffort: "" }, kept);
    expect(readLaunchChoices(kept)).toEqual({ antigravity: { model: "Gemini (High)", reasoningEffort: "high" }, codex: {} });
  });
});
