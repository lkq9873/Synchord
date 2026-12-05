import { describe, expect, it } from "vitest";

import { reviewHandoffPrompt, reviseHandoffPrompt, skippedReviewRevisePrompt, workflowTurns } from "./workflowPresentation";

describe("workflow presentation", () => {
  it("keeps turn responses separated by Synchord turn ownership", () => {
    const events = [
      { sessionId: "s", seq: 1, turnId: "one", event: { type: "turn_started" as const, prompt: "first", attachments: [] } },
      { sessionId: "s", seq: 2, turnId: "two", event: { type: "turn_started" as const, prompt: "second", attachments: [] } },
      { sessionId: "s", seq: 3, turnId: "one", event: { type: "agent_message_chunk" as const, text: "answer one" } },
      { sessionId: "s", seq: 4, turnId: "two", event: { type: "agent_message_chunk" as const, text: "answer two" } },
    ];
    expect(workflowTurns(events).map((turn) => [turn.prompt, turn.response])).toEqual([
      ["first", "answer one"],
      ["second", "answer two"],
    ]);
  });

  it("prepares a bounded review draft without sending it", () => {
    const prompt = reviewHandoffPrompt("Codex", "12345678-rest", [
      { sessionId: "s", seq: 1, turnId: "t", event: { type: "turn_started", prompt: "x".repeat(40_000), attachments: [] } },
    ]);
    expect(prompt).toContain("Review the following Synchord work from Codex");
    expect(prompt).toContain("Source transcript truncated");
    expect(prompt.length).toBeLessThan(33_000);
  });

  it("prepares a bounded revise draft from review output without sending it", () => {
    const prompt = reviseHandoffPrompt("Claude Code", "abcdef12-rest", [
      { sessionId: "s", seq: 1, turnId: "t", event: { type: "turn_started", prompt: "review notes", attachments: [] } },
      { sessionId: "s", seq: 2, turnId: "t", event: { type: "agent_message_chunk", text: "add tests" } },
    ]);
    expect(prompt).toContain("Revise the implementation using this review from Claude Code");
    expect(prompt).toContain("add tests");
    expect(prompt.length).toBeLessThan(33_000);
  });
});

it("keeps skipped-review drafts within the persisted UTF-8 budget", () => {
  const prompt = skippedReviewRevisePrompt("检查🧪".repeat(6000));
  expect(new TextEncoder().encode(prompt).length).toBeLessThanOrEqual(32768);
  expect(new TextDecoder().decode(new TextEncoder().encode(prompt))).toBe(prompt);
  expect(prompt).toContain("Source transcript truncated");
});
