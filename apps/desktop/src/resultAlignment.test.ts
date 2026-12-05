import { describe, expect, it } from "vitest";

import type { SessionEvent } from "./generated/SessionEvent";
import { alignFanoutResults, alignSequentialResults } from "./resultAlignment";
import { implementReviewReviseRecipe } from "./sequentialRecipes";
import { applySequentialTurnCompleted, beginSequentialStep, skipSequentialStep, startSequentialRun } from "./sequentialWorkflow";

function event(sessionId: string, seq: number, turnId: string, event: SessionEvent["event"]): SessionEvent {
  return { sessionId, seq, turnId, event };
}

describe("result alignment", () => {
  it("aligns fan-out targets without collapsing mixed completion", () => {
    const outcomes = alignFanoutResults([
      {
        sessionId: "a",
        agentName: "Codex",
        title: "Codex worktree",
        workspacePath: "/work/a",
        events: [
          event("a", 1, "t1", { type: "turn_started", prompt: "same prompt", attachments: [] }),
          event("a", 2, "t1", { type: "agent_message_chunk", text: "done a" }),
          event("a", 3, "t1", { type: "turn_completed", status: "completed", stop_reason: "end" }),
        ],
      },
      {
        sessionId: "b",
        agentName: "Claude Code",
        title: "Claude worktree",
        workspacePath: "/work/b",
        events: [
          event("b", 1, "t2", { type: "turn_started", prompt: "same prompt", attachments: [] }),
          event("b", 2, "t2", { type: "turn_completed", status: "cancelled", stop_reason: "interrupt" }),
        ],
      },
    ]);
    expect(outcomes.map((item) => item.status)).toEqual(["succeeded", "cancelled"]);
    expect(outcomes[0].response).toBe("done a");
  });

  it("aligns sequential implement/review/revise outcomes with independent statuses", () => {
    const started = startSequentialRun(
      implementReviewReviseRecipe("Ship review", "implement-session", "review-session"),
      "Implement login.",
      [
        { sessionId: "implement-session", workspacePath: "/work/impl" },
        { sessionId: "review-session", workspacePath: "/work/review" },
      ],
      new Set(["implement-session", "review-session"]),
      { "implement-session": "ready", "review-session": "ready" },
      1,
    );
    if ("error" in started) throw new Error(started.error.message);
    let run = beginSequentialStep(started.run, "impl-turn", 2);
    run = applySequentialTurnCompleted(run, "implement-session", "impl-turn", "completed", false, 3);
    run = skipSequentialStep(run, 4);
    const outcomes = alignSequentialResults(run, [
      {
        sessionId: "implement-session",
        agentName: "Codex",
        title: "Implement",
        workspacePath: "/work/impl",
        events: [
          event("implement-session", 1, "impl-turn", { type: "turn_started", prompt: "Implement login.", attachments: [] }),
          event("implement-session", 2, "impl-turn", { type: "agent_message_chunk", text: "added form" }),
          event("implement-session", 3, "impl-turn", { type: "turn_completed", status: "completed", stop_reason: "end" }),
        ],
      },
      {
        sessionId: "review-session",
        agentName: "Claude Code",
        title: "Review",
        workspacePath: "/work/review",
        events: [],
      },
    ]);
    expect(outcomes.map((item) => [item.role, item.status, item.response])).toEqual([
      ["implement", "succeeded", "added form"],
      ["review", "skipped", undefined],
      ["revise", "pending", undefined],
    ]);
  });
});
