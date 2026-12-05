import { describe, expect, it } from "vitest";

import { stoppable, workflowSummaries } from "./phoneWorkflows";
import type { SequentialRun } from "./sequentialWorkflow";

const run = (id: string, status: SequentialRun["status"], step: SequentialRun["steps"][number]["status"]): SequentialRun => ({
  id, recipeId: "implement-review", recipeName: "Implement, then review", createdAtUnixMs: 1, updatedAtUnixMs: 2, currentStepIndex: 0, status,
  taskPrompt: "the user's own task words", preparedPrompt: "a prepared prompt", preparedStepId: "s1",
  steps: [{ id: "s1", role: "implement", sessionId: "a", workspacePath: "/w", status: step, ...(step === "running" ? { turnId: "t1" } : {}) }],
});

describe("what a paired phone is told of the workflow runs", () => {
  it("names each run's steps and where it stands, never its prompts or folders", () => {
    const [summary] = workflowSummaries([run("r1", "running", "running")], "r1");
    expect(summary).toEqual({
      id: "r1", name: "Implement, then review", updatedAtUnixMs: 2, status: "running", currentStepIndex: 0,
      steps: [{ id: "s1", role: "implement", sessionId: "a", status: "running", turnId: "t1" }],
      canStop: true,
    });
    expect(JSON.stringify(summary)).not.toMatch(/task words|prepared prompt|\/w/);
  });

  it("lets only the active run be stopped, while a step runs or waits to be sent", () => {
    expect(stoppable(run("r1", "ready_to_send", "ready_to_send"), "r1")).toBe(true);
    expect(stoppable(run("r1", "running", "running"), "r2")).toBe(false);
    for (const status of ["stopped", "completed", "failed", "partial_failed", "recovery_required"] as const) {
      expect(stoppable(run("r1", status, "cancelled"), "r1"), status).toBe(false);
    }
    expect(workflowSummaries([run("r1", "running", "running"), run("r2", "completed", "succeeded")], "r1").map((item) => item.canStop)).toEqual([true, false]);
  });
});
