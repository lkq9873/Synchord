import { describe, expect, it } from "vitest";

import { firstUnforkableTurn } from "./forkLimits";
import type { TurnSegment } from "./sessionHydration";

const text: TurnSegment = { type: "text", key: "t", text: "done" };
const subagent: TurnSegment = { type: "tool", key: "s", tool: { id: "s", title: "Subagent", status: "completed", kind: "agent",
  detail: { type: "text", input: { text: "Explorer\nList the crates" } } } };
const browser: TurnSegment = { type: "tool", key: "b", tool: { id: "b", title: "browserSubagent", status: "completed", kind: "agent" } };
const turns = (...segments: TurnSegment[][]) => segments.map((each) => ({ segments: each }));

describe("where Antigravity cannot fork", () => {
  it("is from the first turn that delegated to a subagent on", () => {
    expect(firstUnforkableTurn("antigravity", turns([text], [subagent, text], [text]))).toBe(1);
    // A conversation whose first turn ran one cannot fork at all.
    expect(firstUnforkableTurn("antigravity", turns([subagent], [text]))).toBe(0);
  });

  it("is nowhere without a subagent, after the browser subagent, or for another Agent", () => {
    expect(firstUnforkableTurn("antigravity", turns([text], [text]))).toBeUndefined();
    expect(firstUnforkableTurn("antigravity", turns([browser], [text]))).toBeUndefined();
    expect(firstUnforkableTurn("claude", turns([subagent]))).toBeUndefined();
  });
});
