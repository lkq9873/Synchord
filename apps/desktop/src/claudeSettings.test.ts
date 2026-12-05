import { describe, expect, it } from "vitest";

import { editable, matching, parseTyped, shadowingSource, valueAt, winningSource } from "./claudeSettings";
import type { ClaudeSettingKey } from "./generated/ClaudeSettingKey";
import type { ClaudeSettings } from "./generated/ClaudeSettings";

const key = (name: string, kind: string, extra: Partial<ClaudeSettingKey> = {}): ClaudeSettingKey => ({ key: name, kind, description: `${name} does a thing`, scopes: ["user", "project", "local"], ...extra });
const settings: ClaudeSettings = {
  keys: [key("cleanupPeriodDays", "integer", { defaultValue: 30 }), key("effortLevel", "enum", { choices: ["low", "high"] }), key("fallbackModel", "string_list")],
  values: { cleanupPeriodDays: 7, effortLevel: "high" },
  sources: [
    { scope: "user", values: { cleanupPeriodDays: 14, effortLevel: "low" } },
    { scope: "project", values: { effortLevel: "high" } },
    { scope: "local", values: { cleanupPeriodDays: 7 } },
  ],
};

describe("Claude Code's own settings", () => {
  it("say which file sets what is in effect, local over project over user", () => {
    expect(winningSource(settings, "cleanupPeriodDays")).toBe("local");
    expect(winningSource(settings, "effortLevel")).toBe("project");
    expect(winningSource(settings, "fallbackModel")).toBeUndefined();
    expect(valueAt(settings, "user", "cleanupPeriodDays")).toBe(14);
    expect(valueAt(settings, "project", "cleanupPeriodDays")).toBeUndefined();
    // A managed layer outranks every file.
    expect(winningSource({ ...settings, sources: [...settings.sources, { scope: "policySettings", values: { effortLevel: "low" } }] }, "effortLevel")).toBe("policySettings");
  });

  it("name the file a write would not move past", () => {
    expect(shadowingSource(settings, "cleanupPeriodDays", "user")).toBe("local");
    expect(shadowingSource(settings, "cleanupPeriodDays", "local")).toBeUndefined();
    expect(shadowingSource(settings, "effortLevel", "local")).toBeUndefined();
  });

  it("read a typed value by the key's kind", () => {
    expect(parseTyped(settings.keys[0], " 21 ")).toEqual({ value: 21 });
    expect(parseTyped(settings.keys[0], "2.5")).toEqual({ problem: "number" });
    expect(parseTyped(settings.keys[1], "ultra")).toEqual({ problem: "choice" });
    expect(parseTyped(settings.keys[2], "claude-haiku-5-5\n\n claude-sonnet-5-5 ")).toEqual({ value: ["claude-haiku-5-5", "claude-sonnet-5-5"] });
    expect(editable(settings.keys[2], ["a", "b"])).toBe("a\nb");
    expect(editable(settings.keys[0], 7)).toBe("7");
  });

  it("find a key by its name or its description", () => {
    expect(matching(settings.keys, "effort").map((each) => each.key)).toEqual(["effortLevel"]);
    expect(matching(settings.keys, "fallback thing").map((each) => each.key)).toEqual(["fallbackModel"]);
    expect(matching(settings.keys, "")).toHaveLength(3);
  });
});
