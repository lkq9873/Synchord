import { describe, expect, it } from "vitest";

import { safetyCheckNote, safetyCheckNotes } from "./safetyChecks";

/** agentd's notes as they were measured. */
const ACTIVE = "Auto mode is active: if a command leaves the terminal sandbox, Antigravity runs an extra server-side safety-model check (PolicyGuardian) whose tokens are not reported in conversation modelUsage totals.";
const INCLUDES = (count: number) => `Includes ${count} Auto safety-model check${count === 1 ? "" : "s"} (PolicyGuardian): Antigravity runs that command safety judge on the server outside recorded modelUsage and context window totals, so its calls and tokens are not reported or mixed into model or subagent counts.`;
const OBSERVED = "Observed 4 Auto safety-model command checks (PolicyGuardian) outside the sandbox. Antigravity runs this extra server-side safety model without recording its tokens in local conversation logs, so those calls are not mixed into the model totals.";
const TODAY = "Observed 1 Auto safety-model command check today (PolicyGuardian) outside the sandbox. Antigravity runs this extra server-side safety model without recording its tokens in local conversation logs, so those calls are not mixed into today's model totals.";
const GENERAL = "Auto safety-model checks (when a command leaves the terminal sandbox under Auto mode) run on an extra server-side model whose tokens are omitted from local Antigravity conversation records.";

describe("Antigravity's Auto safety checks in the reader's language", () => {
  it("says each of agentd's sentences, with its count", () => {
    expect(safetyCheckNote("zh-Hans", INCLUDES(1))).toBe("另有 1 次 Auto 安全检查：要出沙箱的命令由 Antigravity 服务器上的安全模型判断，它占服务器额度，不计在这里。");
    expect(safetyCheckNote("en", INCLUDES(3))).toContain("3 Auto safety checks:");
    expect(safetyCheckNote("en", OBSERVED)).toContain("4 Auto safety checks:");
    expect(safetyCheckNote("zh-Hans", TODAY)).toMatch(/^今天另有 1 次/);
    expect(safetyCheckNote("ja", ACTIVE)).toContain("Auto では");
    expect(safetyCheckNote("zh-Hans", GENERAL)).toMatch(/^Auto 档下/);
  });

  it("draws no other note, and each once", () => {
    expect(safetyCheckNote("zh-Hans", "Estimated from recorded text since the last observed compaction at four Unicode characters per token")).toBeUndefined();
    expect(safetyCheckNotes("en", [ACTIVE, ACTIVE, "something else"])).toHaveLength(1);
    expect(safetyCheckNotes("en", undefined)).toEqual([]);
  });
});
