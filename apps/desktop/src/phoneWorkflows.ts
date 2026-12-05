import type { PhoneWorkflowSummary } from "./phoneContract";
import type { SequentialRun } from "./sequentialWorkflow";

/**
 * Whether a paired phone may stop a run: the one this workbench holds open,
 * with a step under way or one still to send. The host takes a stop for no
 * other (`electron/host/phone/workflows.ts` refuses the whole list when a
 * run in any other state says it can be stopped), and a run that failed or
 * waits for recovery has no turn running and sends nothing by itself.
 */
export function stoppable(run: SequentialRun, activeRunId: string | undefined): boolean {
  return run.id === activeRunId && (run.status === "running" || run.status === "ready_to_send");
}

/** A name as the host takes it: it refuses control characters and lone surrogates. */
const hostText = (value: string) => value.replace(/[\p{Cc}\p{Cs}]/gu, " ");

/**
 * What a paired phone is told of the sequential workflow runs kept in this
 * window: each run's steps and where it stands, never its
 * prompts or its recipe. Only the active run can be stopped from there.
 */
export function workflowSummaries(runs: SequentialRun[], activeRunId: string | undefined): PhoneWorkflowSummary[] {
  return runs.map((run) => ({
    id: run.id,
    name: hostText(run.recipeName),
    updatedAtUnixMs: run.updatedAtUnixMs,
    status: run.status,
    currentStepIndex: run.currentStepIndex,
    steps: run.steps.map((step) => ({
      id: step.id, role: step.role, sessionId: step.sessionId, status: step.status,
      ...(step.turnId ? { turnId: step.turnId } : {}),
    })),
    canStop: stoppable(run, activeRunId),
  }));
}
