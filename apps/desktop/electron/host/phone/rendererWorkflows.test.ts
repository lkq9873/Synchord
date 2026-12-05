import { expect, it } from "vitest";

import { workflowSummaries } from "../../../src/phoneWorkflows";
import { SEQUENTIAL_RUN_STATUSES, SEQUENTIAL_STEP_STATUSES, type SequentialRun } from "../../../src/sequentialWorkflow";
import { WorkflowBridge } from "./workflows";

const run = (id: string, status: SequentialRun["status"], step: SequentialRun["steps"][number]["status"]): SequentialRun => ({
  id, recipeId: "implement-review", recipeName: "Implement, then review", createdAtUnixMs: 1, updatedAtUnixMs: 2, currentStepIndex: 0, status,
  taskPrompt: "the user's own task words", preparedPrompt: "a prepared prompt", preparedStepId: "s1",
  steps: [{ id: "s1", role: "implement", sessionId: "a", workspacePath: "/w", status: step, ...(step === "running" ? { turnId: "t1" } : {}) }],
});

// The workbench's side of the workflow bridge (`src/phoneWorkflows.ts`) put
// to this one. The bridge refuses a whole list for one entry it does not
// take, and a paired phone is then told nothing of any run.
it("takes what the workbench says of a run in every state it and its steps can be in", async () => {
  const host = new WorkflowBridge(() => true, () => undefined);
  for (const status of SEQUENTIAL_RUN_STATUSES) {
    for (const step of SEQUENTIAL_STEP_STATUSES) {
      const runs = [run("r1", status, step), run("r2", status, step)];
      expect(() => host.publish({ runs: workflowSummaries(runs, "r1") }), `${status}/${step}`).not.toThrow();
    }
  }
  // A run the workbench calls stoppable is one this lets a phone stop.
  const { workflowRevision } = host.publish({ runs: workflowSummaries([run("r1", "running", "running")], "r1") });
  let stop: Promise<unknown> | undefined;
  expect(() => { stop = host.stop("r1", workflowRevision, () => undefined); }).not.toThrow();
  host.lost(); // settles the stop nothing here answers
  await expect(stop).rejects.toBeTruthy();
  // A name is a person's words, pasted from anywhere.
  const named = { ...run("r1", "running", "running"), recipeName: "Fix\tthe\u0000pool \ud83d" };
  expect(() => host.publish({ runs: workflowSummaries([named], "r1") })).not.toThrow();
  expect(workflowSummaries([named], "r1")[0].name).toBe("Fix the pool  ");
});
