import { expect, it } from "vitest";

import type { SessionConfigOption } from "./generated/SessionConfigOption";
import { chooseOrchestrator, orchestratorTaken, ownEffort } from "./orchestratorPair";

const CARBON = "Gemini 4 Carbon (Medium)";
const NEON = "Gemini 4 Neon (High)";
const OSS = "GPT-OSS 120B (Medium)";
const EFFORTS: Record<string, string[]> = { [CARBON]: ["low", "medium", "high"], [NEON]: ["low", "medium", "high", "xhigh"], "Claude Opus 5.5 (Low)": ["low", "medium", "high"], [OSS]: [] };
const effortsOf = (model: string) => EFFORTS[model] ?? [];

const option = (id: string, currentValue: string, choices: [string, string][]): SessionConfigOption =>
  ({ id, name: id, category: "model", currentValue, changeBehavior: "live", choices: choices.map(([value, name]) => ({ value, name })) });
const tiers = (model: string, startPage: boolean): [string, string][] =>
  [...(startPage ? [["", "Agent default"] as [string, string]] : []), ...effortsOf(model).map((effort) => [effort, effort] as [string, string])];
const models: [string, string][] = [["", "Agent default"], [CARBON, "Gemini 4 Carbon"], [NEON, "Gemini 4 Neon"], [OSS, OSS]];

/** The start page's rows: a model's effort row where it has more than one. */
function startPage(plan: string, planEffort: string, execution: string, executionEffort: string) {
  return [
    option("orchestrator_plan_model", plan, models),
    ...(effortsOf(plan).length > 1 ? [option("orchestrator_plan_effort", planEffort, tiers(plan, true))] : []),
    option("orchestrator_execution_model", execution, models),
    ...(effortsOf(execution).length > 1 ? [option("orchestrator_execution_effort", executionEffort, tiers(execution, true))] : []),
  ];
}

it("reads the effort a model runs at by itself from its id", () => {
  expect(ownEffort(CARBON, effortsOf(CARBON))).toBe("medium");
  expect(ownEffort("Gemini 4 Neon (XHigh)", effortsOf(NEON))).toBe("xhigh");
  expect(ownEffort("Orchestrator", ["low"])).toBeUndefined();
});

it("takes one model on both sides at two efforts, and greys the one the other side uses", () => {
  // The plan on its default, medium: that tier and the default, which is medium too.
  expect(orchestratorTaken(startPage(CARBON, "", CARBON, "low"))).toEqual({
    orchestrator_plan_effort: { low: { side: "execution", what: "effort" } },
    orchestrator_execution_effort: { "": { side: "plan", what: "effort" }, medium: { side: "plan", what: "effort" } },
  });
  // Two models hold nothing back, and neither does the Agent's default, not known yet.
  expect(orchestratorTaken(startPage(CARBON, "high", NEON, "high"))).toEqual({});
  expect(orchestratorTaken(startPage("", "", "", ""))).toEqual({});
  expect(orchestratorTaken([option("model", CARBON, models)])).toEqual({});
});

it("offers a model with one effort to one side only", () => {
  expect(orchestratorTaken(startPage(OSS, "", CARBON, "")).orchestrator_execution_model).toEqual({ [OSS]: { side: "plan", what: "model" } });
  expect(orchestratorTaken(startPage(CARBON, "", OSS, "")).orchestrator_plan_model).toEqual({ [OSS]: { side: "execution", what: "model" } });
});

it("works the same from a conversation's rows, where a model's value is its variant", () => {
  const conversation = [
    option("orchestrator_plan_model", "Gemini 4 Carbon (High)", [["Gemini 4 Carbon (High)", "Gemini 4 Carbon"], [NEON, "Gemini 4 Neon"]]),
    option("orchestrator_plan_effort", "high", tiers(CARBON, false)),
    option("orchestrator_execution_model", "Gemini 4 Carbon (Low)", [["Gemini 4 Carbon (Low)", "Gemini 4 Carbon"], [NEON, "Gemini 4 Neon"]]),
    option("orchestrator_execution_effort", "low", tiers(CARBON, false)),
  ];
  expect(orchestratorTaken(conversation)).toEqual({
    orchestrator_plan_effort: { low: { side: "execution", what: "effort" } },
    orchestrator_execution_effort: { high: { side: "plan", what: "effort" } },
  });
});

it("moves a side off the other's effort as the same model is chosen for it, down to carry out and up to plan", () => {
  const choose = (current: Record<string, string>, id: string, value: string) => chooseOrchestrator(current, id, value, effortsOf);
  // The plan on its default, medium.
  expect(choose({ orchestrator_plan_model: CARBON }, "orchestrator_execution_model", CARBON)).toEqual({
    orchestrator_plan_model: CARBON, orchestrator_execution_model: CARBON, orchestrator_execution_effort: "low",
  });
  expect(choose({ orchestrator_execution_model: CARBON, orchestrator_execution_effort: "medium" }, "orchestrator_plan_model", CARBON).orchestrator_plan_effort).toBe("high");
  // The other side off the default already: the default stays.
  expect(choose({ orchestrator_plan_model: CARBON, orchestrator_plan_effort: "high" }, "orchestrator_execution_model", CARBON).orchestrator_execution_effort).toBe("");
  // Nothing lower than the plan's: up.
  expect(choose({ orchestrator_plan_model: "Claude Opus 5.5 (Low)" }, "orchestrator_execution_model", "Claude Opus 5.5 (Low)").orchestrator_execution_effort).toBe("medium");
  // Another model starts on its default, and an effort changes nothing else.
  expect(choose({ orchestrator_plan_model: CARBON, orchestrator_plan_effort: "high" }, "orchestrator_plan_model", NEON)).toEqual({ orchestrator_plan_model: NEON, orchestrator_plan_effort: "" });
  expect(choose({ orchestrator_plan_model: CARBON }, "orchestrator_plan_effort", "low")).toEqual({ orchestrator_plan_model: CARBON, orchestrator_plan_effort: "low" });
});
