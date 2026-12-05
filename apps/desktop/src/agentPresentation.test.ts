import { describe, expect, it } from "vitest";
import { normalizeBuiltinOrder, presentedAgents, reorderBuiltinAgents } from "./agentPresentation";
import type { AgentDescriptor } from "./generated/AgentDescriptor";

const descriptor = (id: AgentDescriptor["id"], name: string = id): AgentDescriptor => ({
  id, name, available: true, capabilities: [], models: [], reasoningEfforts: [], transports: [],
});

describe("Agent presentation", () => {
  it("leaves out the Agents the user hid and follows the saved order", () => {
    const result = presentedAgents(
      [descriptor("muse"), descriptor("codex"), descriptor("grok")],
      { hiddenBuiltinAgents: ["grok"], builtinAgentOrder: ["codex"] },
    );
    expect(result.map((agent) => agent.id)).toEqual(["codex", "muse"]);
  });

  it("normalizes duplicates and appends every Agent the order does not name", () => {
    expect(normalizeBuiltinOrder(["muse", "muse"])).toEqual([
      "muse", "codex", "claude", "antigravity", "grok",
    ]);
  });
});

describe("reorderBuiltinAgents", () => {
  const order = normalizeBuiltinOrder([]);

  /**
   * Not the swap the arrow buttons used. Dragging a row three places down and
   * swapping it with whatever sits there would move that one three places up,
   * which is not what dropping something looks like: the rows in between shift
   * by one instead.
   */
  it("moves the dragged Agent to the position, shifting the rest by one", () => {
    const [first, second, third, fourth] = order;
    expect(reorderBuiltinAgents(order, first, 2).slice(0, 4)).toEqual([second, third, first, fourth]);
    expect(reorderBuiltinAgents(order, fourth, 0).slice(0, 4)).toEqual([fourth, first, second, third]);
  });

  it("returns the order unchanged when nothing would move", () => {
    // A drop on the row you picked up must not write a settings document.
    expect(reorderBuiltinAgents(order, order[1], 1)).toEqual(order);
  });

  it("clamps a target outside the list rather than dropping the Agent", () => {
    const [first] = order;
    expect(reorderBuiltinAgents(order, first, 999).at(-1)).toBe(first);
    expect(reorderBuiltinAgents(order, order.at(-1)!, -5)[0]).toBe(order.at(-1));
    // Whatever happens, every Agent is still there exactly once.
    for (const target of [-5, 0, 2, 999]) {
      const next = reorderBuiltinAgents(order, first, target);
      expect(new Set(next).size).toBe(order.length);
      expect(next).toHaveLength(order.length);
    }
  });

  it("normalises a stored order that is missing or duplicated", () => {
    // Settings can hold an order written by an older build; reordering must not
    // be the place that loses an Agent.
    const partial = [order[2], order[2]] as typeof order;
    const next = reorderBuiltinAgents(partial, order[0], 0);
    expect(next).toHaveLength(order.length);
    expect(next[0]).toBe(order[0]);
  });
});
