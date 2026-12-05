import { expect, it } from "vitest";

import type { SessionCommand } from "./generated/SessionCommand";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import { oneTurnModel } from "./oneTurnModel";

const commands: SessionCommand[] = [
  { name: "model", description: "Choose the model", inputHint: "<model>", aliases: ["m"], action: { type: "set_config_option", config_id: "model" } },
  { name: "effort", description: "Choose the effort", aliases: [], action: { type: "set_config_option", config_id: "thought_level" } },
];
const model = (changeBehavior: SessionConfigOption["changeBehavior"] = "live"): SessionConfigOption => ({
  id: "model", name: "Model", category: "model", currentValue: "opus", changeBehavior,
  choices: [{ value: "opus", name: "Opus 5.5" }, { value: "sonnet", name: "Sonnet 5.5" }, { value: "sonnet[1m]", name: "Sonnet 5.5 (1M)" }],
});

it("reads the model by its value or its menu name, the longest that fits, and sends the words after it", () => {
  expect(oneTurnModel("/model sonnet fix the typo in README", commands, [model()])).toEqual({
    value: "sonnet", name: "Sonnet 5.5", prompt: "fix the typo in README", current: "Opus 5.5", sameAsCurrent: false, live: true,
  });
  // The alias, a name with its space, and a longer name over its prefix.
  expect(oneTurnModel("/m Sonnet 5.5 fix it", commands, [model()])?.value).toBe("sonnet");
  expect(oneTurnModel("/model Sonnet 5.5 (1M) read the whole log", commands, [model()])).toMatchObject({ value: "sonnet[1m]", prompt: "read the whole log" });
  // Words over several lines stay whole.
  expect(oneTurnModel("/model sonnet first line\nsecond line", commands, [model()])?.prompt).toBe("first line\nsecond line");
});

// Claude Code names its models "Sonnet" and says "Sonnet 5.5 · …": the menu's name is the one said and found.
it("says and finds a model by the name the menu shows", () => {
  const claude: SessionConfigOption = { ...model(), currentValue: "opus", choices: [
    { value: "opus", name: "Opus", description: "Opus 5.5 · Most capable" }, { value: "sonnet", name: "Sonnet", description: "Sonnet 5.5 · Best for everyday tasks" },
  ] };
  expect(oneTurnModel("/model sonnet fix it", commands, [claude])).toMatchObject({ name: "Sonnet 5.5", current: "Opus 5.5" });
  expect(oneTurnModel("/model Sonnet 5.5 fix it", commands, [claude])).toMatchObject({ value: "sonnet", prompt: "fix it" });
});

it("leaves the other forms to what they were", () => {
  // The model alone still changes the conversation's.
  expect(oneTurnModel("/model sonnet", commands, [model()])).toBeUndefined();
  // Not a model the menu lists, or not the model command.
  expect(oneTurnModel("/model haiku fix it", commands, [model()])).toBeUndefined();
  expect(oneTurnModel("/model sonnetfix it", commands, [model()])).toBeUndefined();
  expect(oneTurnModel("/effort high fix it", commands, [model()])).toBeUndefined();
  expect(oneTurnModel("fix it", commands, [model()])).toBeUndefined();
  // The conversation's own model: a plain message; one chosen at the start only: found, to be refused.
  expect(oneTurnModel("/model opus fix it", commands, [model()])).toMatchObject({ sameAsCurrent: true, prompt: "fix it" });
  expect(oneTurnModel("/model sonnet fix it", commands, [model("new_session")])).toMatchObject({ live: false });
});
