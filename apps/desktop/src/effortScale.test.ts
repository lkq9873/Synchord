import { describe, expect, it } from "vitest";

import { phoneSettings } from "../../../packages/phone-client/conversationChoices";
import { launchReasoningEfforts } from "./agentTransports";
import { effortMaxed, orderEffortScale } from "./effortScale";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { SessionConfigOption } from "./generated/SessionConfigOption";

/**
 * Grok Build's maxed effort read "Low" again. Its own
 * notice after a change lists the tiers highest first; every surface draws
 * the last tier as the top. One rule orders every list, wherever it came from.
 */
describe("an effort scale reads lowest first on every surface", () => {
  const choice = (value: string) => ({ value, name: value });
  const grokNotice = ["xhigh", "high", "medium", "low"];

  it("orders tiers, keeps the Agent's default ahead and unknown tiers after", () => {
    expect(orderEffortScale(grokNotice)).toEqual(["low", "medium", "high", "xhigh"]);
    expect(orderEffortScale(["max", "", "turbo", "minimal", "ultracode", "high"])).toEqual(["", "minimal", "high", "max", "turbo", "ultracode"]);
    expect(orderEffortScale(grokNotice.map(choice)).map((level) => level.value)).toEqual(["low", "medium", "high", "xhigh"]);
    // The five Agents' own scales, as discovery listed them on 2026-10-10, are already in order.
    for (const scale of [["low", "medium", "high", "xhigh"], ["minimal", "low", "medium", "high", "xhigh", "max"], ["low", "medium", "high", "max"]]) {
      expect(orderEffortScale(scale)).toEqual(scale);
    }
  });

  it("draws the top tier as the top one, not the last listed", () => {
    const choices = grokNotice.map(choice);
    expect(effortMaxed(choices, "xhigh")).toBe(true);
    expect(effortMaxed(choices, "low")).toBe(false);
  });

  it("offers a new conversation the same order, per model and for the Agent", () => {
    const agent = { id: "grok", reasoningEfforts: grokNotice, modelReasoningEfforts: [{ model: "grok-4.7", efforts: grokNotice }] } as unknown as AgentDescriptor;
    expect(launchReasoningEfforts(agent, "grok-4.7")).toEqual(["low", "medium", "high", "xhigh"]);
    expect(launchReasoningEfforts(agent, "grok-4.6")).toEqual(["low", "medium", "high", "xhigh"]);
    expect(launchReasoningEfforts(agent, "grok-4.5")).toEqual(["low", "medium", "high"]);
  });

  it("gives the phone clients a conversation's scale in that order", () => {
    const options = [
      { id: "model", name: "Model", currentValue: "grok-4.7", choices: [choice("grok-4.7"), choice("grok-4.5")], changeBehavior: "live" },
      { id: "reasoning_effort", name: "Effort", currentValue: "low", choices: grokNotice.map(choice), changeBehavior: "live" },
    ] as SessionConfigOption[];
    const [model, effort] = phoneSettings(options);
    expect(model.choices.map((level) => level.value)).toEqual(["grok-4.7", "grok-4.5"]);
    expect(effort.choices.map((level) => level.value)).toEqual(["low", "medium", "high", "xhigh"]);
  });
});
