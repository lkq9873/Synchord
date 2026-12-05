import { describe, expect, it } from "vitest";

import { categoryName, categoryRows, contextShare, isEstimated, untilAutoCompact } from "./sessionContext";
import { CLAUDE, CODEX, GROK } from "./sessionContext.test.fixtures";

describe("a conversation's context reading", () => {
  it("is a share only where the window was reported", () => {
    expect(contextShare(CLAUDE)).toEqual({ used: 22397, window: 1000000, fraction: 0.022397 });
    expect(contextShare({ ...CLAUDE, windowTokens: null })).toBeUndefined();
    expect(contextShare({ ...CLAUDE, usedTokens: null })).toBeUndefined();
  });

  it("lists what is in use, what is reserved and free, then what loads when used", () => {
    expect(categoryRows(CLAUDE).map((row) => `${row.kind}:${row.id}`)).toEqual([
      "used:system_prompt", "used:system_tools", "used:skills", "used:messages",
      "buffer:autocompact_buffer", "free:free_space", "deferred:system_tools_(deferred)",
    ]);
    // Grok Build names only some of what it holds: the rest is in use, not broken down.
    expect(categoryRows(GROK).at(-1)).toEqual({ id: "rest", label: "", tokens: 18650 - 3175 - 195, kind: "rest", estimated: false });
    // An estimate already accounts for its remainder.
    expect(categoryRows(CODEX).some((row) => row.kind === "rest")).toBe(false);
  });

  it("says how far automatic compaction is, by its tokens or its share, and nothing when off or unknown", () => {
    expect(untilAutoCompact(CLAUDE)).toBe(967000 - 22397);
    expect(untilAutoCompact(GROK)).toBe(204800 - 18650);
    expect(untilAutoCompact({ ...CLAUDE, autoCompactEnabled: false })).toBeUndefined();
    expect(untilAutoCompact(CODEX)).toBeUndefined();
  });

  it("marks an estimate, and names each Agent's parts in the reader's language", () => {
    expect(isEstimated(CODEX)).toBe(true);
    expect(isEstimated(CLAUDE)).toBe(false);
    expect(categoryName("zh-Hans", { id: "system_and_tools", label: "System prompt and tools (unattributed)" })).toBe("系统提示和工具");
    expect(categoryName("ja", { id: "Skills", label: "Skills" })).toBe("スキル");
    expect(categoryName("zh-Hans", { id: "custom_thing", label: "Custom thing" })).toBe("Custom thing");
    expect(categoryName("en", { id: "skills", label: "Skills" })).toBe("Skills");
  });
});
