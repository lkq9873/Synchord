import { describe, expect, it } from "vitest";

import { implementReviewReviseRecipe } from "./sequentialRecipes";
import {
  SEQUENTIAL_RUNS_KEY,
  applySequentialAgentExited,
  applySequentialTurnCompleted,
  beginSequentialStep,
  bindPreparedPrompt,
  buildSequentialStepPrompt,
  cancelSequentialStep,
  deriveSequentialRunStatus,
  mapTurnOutcome,
  readSequentialRuns,
  resumeSequentialRun,
  retrySequentialStep,
  sharedWorkspaceWarning,
  skipSequentialStep,
  startSequentialRun,
  stopSequentialRun,
  writeSequentialRuns,
} from "./sequentialWorkflow";

const sessions = [
  { sessionId: "implement-session", workspacePath: "/work/impl" },
  { sessionId: "review-session", workspacePath: "/work/review" },
];
const live = new Set(["implement-session", "review-session"]);
const idle = { "implement-session": "ready", "review-session": "ready" } as const;

function recipe() {
  return implementReviewReviseRecipe("Ship review", "implement-session", "review-session");
}

function started() {
  const result = startSequentialRun(recipe(), "Implement the login form.", sessions, live, idle, 10);
  if ("error" in result) throw new Error(result.error.message);
  return result.run;
}

describe("sequential workflow runtime", () => {
  it("starts an inspectable implement step without sending", () => {
    const run = started();
    expect(run.status).toBe("ready_to_send");
    expect(run.steps.map((step) => step.status)).toEqual(["ready_to_send", "pending", "pending"]);
    expect(run.preparedPrompt).toContain("login form");
    expect(run.steps[0].turnId).toBeUndefined();
    // Implement and revise use the same session, not two owners of one checkout.
    expect(sharedWorkspaceWarning(run)).toBeUndefined();
  });

  it("keeps independent succeeded, failed, cancelled, skipped, partial, and recovery states", () => {
    let run = started();
    run = beginSequentialStep(run, "turn-impl", 11);
    run = applySequentialTurnCompleted(run, "implement-session", "turn-impl", "completed", false, 12);
    expect(run.steps[0].status).toBe("succeeded");
    expect(run.currentStepIndex).toBe(1);
    run = bindPreparedPrompt(run, "Review this work.", 13);
    run = beginSequentialStep(run, "turn-review", 14);
    run = applySequentialTurnCompleted(run, "review-session", "turn-review", "completed", true, 15);
    expect(run.steps[1].status).toBe("partial_failed");
    expect(run.currentStepIndex).toBe(1);
    expect(run.status).toBe("partial_failed");
    run = skipSequentialStep(run, 16);
    expect(run.steps[1].status).toBe("skipped");
    expect(run.currentStepIndex).toBe(2);
    run = bindPreparedPrompt(run, "Revise from the skipped review.", 17);
    run = beginSequentialStep(run, "turn-revise", 18);
    run = applySequentialTurnCompleted(run, "implement-session", "turn-revise", "failed", false, 19);
    expect(run.steps[2].status).toBe("failed");
    const retried = retrySequentialStep(run, sessions, live, idle, "Retry revise.", 20);
    expect(retried.error).toBeUndefined();
    run = beginSequentialStep(retried.run, "turn-revise-2", 21);
    run = cancelSequentialStep(run, 22);
    expect(run.steps.map((step) => step.status)).toEqual(["succeeded", "skipped", "cancelled"]);
    expect(overallIndependent(run.steps.map((step) => step.status))).toBe(true);
  });

  it("maps cancel, process exit, and mixed terminals without collapsing success", () => {
    expect(mapTurnOutcome("cancelled", false)).toBe("cancelled");
    expect(mapTurnOutcome("failed", true)).toBe("failed");
    expect(mapTurnOutcome("completed", true)).toBe("partial_failed");
    let run = started();
    run = beginSequentialStep(run, "turn-impl", 11);
    run = applySequentialAgentExited(run, "implement-session", 12);
    expect(run.steps[0].status).toBe("recovery_required");
    expect(run.status).toBe("recovery_required");
    run = skipSequentialStep(run, 13);
    run = skipSequentialStep(run, 14);
    run = skipSequentialStep(run, 15);
    expect(run.steps.every((step) => step.status === "skipped")).toBe(true);
    expect(deriveSequentialRunStatus(run)).toBe("partial_failed");
  });

  it("refuses overlapping modifying turns on one checkout and recovers stale sessions", () => {
    const shared = [
      { sessionId: "implement-session", workspacePath: "/work/same" },
      { sessionId: "review-session", workspacePath: "/work/same" },
    ];
    const blocked = startSequentialRun(
      recipe(),
      "Implement the login form.",
      shared,
      live,
      { "implement-session": "ready", "review-session": "running" },
      10,
    );
    expect("error" in blocked && blocked.error.code).toBe("peer_running");
    const run = startSequentialRun(recipe(), "Implement the login form.", shared, live, idle, 10);
    if ("error" in run) throw new Error(run.error.message);
    expect(sharedWorkspaceWarning(run.run)).toContain("share /work/same");
    const resumed = resumeSequentialRun(run.run, [{ sessionId: "review-session", workspacePath: "/work/same" }], live, idle, {}, 20);
    expect(resumed.steps[0].status).toBe("recovery_required");
    expect(resumed.status).toBe("recovery_required");
  });

  it("resumes an in-flight step from durable turn completion after restart", () => {
    let run = started();
    run = beginSequentialStep(run, "turn-impl", 11);
    const restored = resumeSequentialRun(run, sessions, live, idle, {
      "turn-impl": { status: "completed" },
    }, 20);
    expect(restored.steps[0].status).toBe("succeeded");
    expect(restored.currentStepIndex).toBe(1);
    const interrupted = resumeSequentialRun(run, sessions, new Set(["review-session"]), idle, {}, 21);
    expect(interrupted.steps[0].status).toBe("recovery_required");
  });

  it("prepares review and revise prompts for inspection without sending", () => {
    let run = started();
    run = beginSequentialStep(run, "turn-impl", 11);
    run = applySequentialTurnCompleted(run, "implement-session", "turn-impl", "completed", false, 12);
    const reviewPrompt = buildSequentialStepPrompt(run, {
      agentName: "Codex",
      sessionId: "implement-session",
      events: [
        { sessionId: "implement-session", seq: 1, turnId: "turn-impl", event: { type: "turn_started", prompt: "Implement the login form.", attachments: [] } },
        { sessionId: "implement-session", seq: 2, turnId: "turn-impl", event: { type: "agent_message_chunk", text: "added form" } },
      ],
    });
    expect(reviewPrompt).toContain("Review the following Synchord work from Codex");
    expect(reviewPrompt).toContain("added form");
    run = skipSequentialStep(run, 13);
    expect(buildSequentialStepPrompt(run)).toContain("The review step was skipped");
  });

  it("persists runs without credentials or auto-send grants and can stop without sending", () => {
    let raw: string | null = null;
    const run = stopSequentialRun(started(), 30);
    expect(run.status).toBe("stopped");
    expect(run.steps[0].status).toBe("cancelled");
    expect(writeSequentialRuns([run], run.id, { setItem: (key, value) => { expect(key).toBe(SEQUENTIAL_RUNS_KEY); raw = value; } })).toBe(true);
    expect(raw).not.toContain("token");
    expect(raw).not.toContain("autoSend");
    expect(readSequentialRuns({ getItem: () => raw }).activeRunId).toBe(run.id);
  });
});

function overallIndependent(statuses: string[]): boolean {
  return new Set(statuses).size === statuses.length;
}
