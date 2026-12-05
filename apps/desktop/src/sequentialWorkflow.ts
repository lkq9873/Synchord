import type { DurableSession } from "./generated/DurableSession";
import type { SessionEvent } from "./generated/SessionEvent";
import type { TurnStatus } from "./generated/TurnStatus";
import type { SequentialRecipe, SequentialStepRole } from "./sequentialRecipes";
import { reviewHandoffPrompt, reviseHandoffPrompt, skippedReviewRevisePrompt } from "./workflowPresentation";

export const SEQUENTIAL_RUNS_KEY = "synchord.sequential.runs.v1";

const MAX_BYTES = 64 * 1024;
const MAX_RUNS = 32;
const MAX_PROMPT_BYTES = 32 * 1024;

export const SEQUENTIAL_STEP_STATUSES = [
  "pending",
  "ready_to_send",
  "running",
  "succeeded",
  "failed",
  "cancelled",
  "skipped",
  "partial_failed",
  "recovery_required",
] as const;
export type SequentialStepStatus = (typeof SEQUENTIAL_STEP_STATUSES)[number];

export const SEQUENTIAL_RUN_STATUSES = [
  "ready_to_send",
  "running",
  "stopped",
  "completed",
  "failed",
  "partial_failed",
  "recovery_required",
] as const;
export type SequentialRunStatus = (typeof SEQUENTIAL_RUN_STATUSES)[number];

export type SequentialActivity = "ready" | "running" | "waiting_approval" | "exited";

export interface SequentialRunStep {
  id: string;
  role: SequentialStepRole;
  sessionId: string;
  workspacePath: string;
  status: SequentialStepStatus;
  turnId?: string;
  error?: string;
}

export interface SequentialRun {
  id: string;
  recipeId: string;
  recipeName: string;
  createdAtUnixMs: number;
  updatedAtUnixMs: number;
  currentStepIndex: number;
  status: SequentialRunStatus;
  taskPrompt: string;
  preparedPrompt?: string;
  preparedStepId?: string;
  steps: SequentialRunStep[];
}

interface RunsDocument {
  schemaVersion: 1;
  activeRunId?: string;
  runs: SequentialRun[];
}

export interface SequentialSessionView {
  sessionId: string;
  workspacePath: string;
}

export interface SequentialStartError {
  code:
    | "invalid_recipe"
    | "empty_prompt"
    | "missing_session"
    | "stale_workspace"
    | "not_live"
    | "peer_running"
    | "capacity";
  message: string;
}

const TERMINAL_STEP: ReadonlySet<SequentialStepStatus> = new Set([
  "succeeded",
  "failed",
  "cancelled",
  "skipped",
  "partial_failed",
]);

function defaultStorage(): Pick<Storage, "getItem" | "setItem"> {
  return globalThis.localStorage ?? { getItem: () => null, setItem: () => undefined };
}

export function readSequentialRuns(storage: Pick<Storage, "getItem"> = defaultStorage()): {
  activeRunId?: string;
  runs: SequentialRun[];
} {
  try {
    const raw = storage.getItem(SEQUENTIAL_RUNS_KEY);
    if (!raw || new TextEncoder().encode(raw).byteLength > MAX_BYTES) return { runs: [] };
    const value: unknown = JSON.parse(raw);
    if (!validDocument(value)) return { runs: [] };
    return { activeRunId: value.activeRunId, runs: value.runs };
  } catch {
    return { runs: [] };
  }
}

export function writeSequentialRuns(
  runs: SequentialRun[],
  activeRunId: string | undefined = undefined,
  storage: Pick<Storage, "setItem"> = defaultStorage(),
): boolean {
  if (!validRuns(runs)) return false;
  if (activeRunId !== undefined && !runs.some((run) => run.id === activeRunId)) return false;
  const document: RunsDocument = activeRunId
    ? { schemaVersion: 1, activeRunId, runs }
    : { schemaVersion: 1, runs };
  const raw = JSON.stringify(document);
  if (new TextEncoder().encode(raw).byteLength > MAX_BYTES) return false;
  storage.setItem(SEQUENTIAL_RUNS_KEY, raw);
  return true;
}

export function startSequentialRun(
  recipe: SequentialRecipe,
  taskPrompt: string,
  sessions: SequentialSessionView[],
  liveSessionIds: ReadonlySet<string>,
  activity: Record<string, SequentialActivity>,
  now = Date.now(),
): { run: SequentialRun } | { error: SequentialStartError } {
  const prompt = taskPrompt.trim();
  if (!prompt) return { error: { code: "empty_prompt", message: "Inspect and keep a non-empty implement prompt before starting." } };
  if (byteLength(prompt) > MAX_PROMPT_BYTES) {
    return { error: { code: "empty_prompt", message: "The inspected implement prompt exceeds the 32 KiB bound." } };
  }
  const byId = new Map(sessions.map((session) => [session.sessionId, session]));
  const steps: SequentialRunStep[] = [];
  for (const [index, step] of recipe.steps.entries()) {
    const session = byId.get(step.sessionId);
    if (!session) {
      return { error: { code: "missing_session", message: `Recipe step ${step.role} references a session that is no longer in Synchord history.` } };
    }
    const gate = sendGate(session, liveSessionIds, activity, sessions);
    if (index === 0 && gate) return { error: gate };
    steps.push({
      id: step.id,
      role: step.role,
      sessionId: step.sessionId,
      workspacePath: session.workspacePath,
      status: index === 0 ? "ready_to_send" : "pending",
    });
  }
  const run: SequentialRun = {
    id: crypto.randomUUID(),
    recipeId: recipe.id,
    recipeName: recipe.name,
    createdAtUnixMs: now,
    updatedAtUnixMs: now,
    currentStepIndex: 0,
    status: "ready_to_send",
    taskPrompt: prompt,
    preparedPrompt: prompt,
    preparedStepId: steps[0]?.id,
    steps,
  };
  return { run: withDerivedStatus(run, now) };
}

export function bindPreparedPrompt(run: SequentialRun, prompt: string, now = Date.now()): SequentialRun {
  const current = run.steps[run.currentStepIndex];
  if (!current || current.status === "running") return run;
  const trimmed = prompt.trim();
  if (!trimmed || byteLength(trimmed) > MAX_PROMPT_BYTES) {
    return withDerivedStatus({
      ...run,
      updatedAtUnixMs: now,
      preparedPrompt: trimmed || undefined,
      preparedStepId: current.id,
      steps: replaceStep(run.steps, current.id, {
        ...current,
        status: current.status === "pending" ? "ready_to_send" : current.status,
        error: trimmed ? "Prepared prompt exceeds the 32 KiB bound." : "The next prompt is empty. Inspect and keep a prompt before sending.",
      }),
    }, now);
  }
  return withDerivedStatus({
    ...run,
    updatedAtUnixMs: now,
    status: "ready_to_send",
    preparedPrompt: trimmed,
    preparedStepId: current.id,
    steps: replaceStep(run.steps, current.id, {
      ...current,
      status: "ready_to_send",
      error: undefined,
    }),
  }, now);
}

export function beginSequentialStep(run: SequentialRun, turnId: string, now = Date.now()): SequentialRun {
  const current = run.steps[run.currentStepIndex];
  if (!current || current.status !== "ready_to_send" || !run.preparedPrompt?.trim()) return run;
  return withDerivedStatus({
    ...run,
    updatedAtUnixMs: now,
    status: "running",
    steps: replaceStep(run.steps, current.id, {
      ...current,
      status: "running",
      turnId,
      error: undefined,
    }),
  }, now);
}

export function applySequentialTurnCompleted(
  run: SequentialRun,
  sessionId: string,
  turnId: string,
  status: TurnStatus,
  hadProtocolError = false,
  now = Date.now(),
): SequentialRun {
  const step = run.steps.find((item) => item.turnId === turnId && item.sessionId === sessionId);
  if (!step || step.status !== "running") return run;
  const mapped = mapTurnOutcome(status, hadProtocolError);
  const nextSteps = replaceStep(run.steps, step.id, { ...step, status: mapped });
  const advanced = mapped === "succeeded" && run.currentStepIndex + 1 < nextSteps.length;
  return withDerivedStatus({
    ...run,
    updatedAtUnixMs: now,
    currentStepIndex: advanced ? run.currentStepIndex + 1 : run.currentStepIndex,
    preparedPrompt: advanced ? undefined : run.preparedPrompt,
    preparedStepId: advanced ? nextSteps[run.currentStepIndex + 1]?.id : run.preparedStepId,
    steps: nextSteps,
  }, now);
}

export function applySequentialAgentExited(run: SequentialRun, sessionId: string, now = Date.now()): SequentialRun {
  const current = run.steps[run.currentStepIndex];
  if (!current || current.sessionId !== sessionId || current.status !== "running") return run;
  return withDerivedStatus({
    ...run,
    updatedAtUnixMs: now,
    steps: replaceStep(run.steps, current.id, {
      ...current,
      status: "recovery_required",
      error: "The step's Agent process exited before the turn completed. Reopen the session, then retry or skip.",
    }),
  }, now);
}

export function skipSequentialStep(run: SequentialRun, now = Date.now()): SequentialRun {
  const current = run.steps[run.currentStepIndex];
  if (!current || current.status === "running" || current.status === "succeeded") return run;
  const skipped = replaceStep(run.steps, current.id, {
    ...current,
    status: "skipped",
    error: undefined,
    turnId: undefined,
  });
  const hasNext = run.currentStepIndex + 1 < skipped.length;
  return withDerivedStatus({
    ...run,
    updatedAtUnixMs: now,
    currentStepIndex: hasNext ? run.currentStepIndex + 1 : run.currentStepIndex,
    preparedPrompt: undefined,
    preparedStepId: hasNext ? skipped[run.currentStepIndex + 1]?.id : undefined,
    steps: skipped,
  }, now);
}

export function cancelSequentialStep(run: SequentialRun, now = Date.now()): SequentialRun {
  const current = run.steps[run.currentStepIndex];
  if (!current) return run;
  if (current.status !== "running" && current.status !== "ready_to_send") return run;
  return withDerivedStatus({
    ...run,
    updatedAtUnixMs: now,
    preparedPrompt: current.status === "ready_to_send" ? undefined : run.preparedPrompt,
    steps: replaceStep(run.steps, current.id, {
      ...current,
      status: "cancelled",
      error: undefined,
    }),
  }, now);
}

export function stopSequentialRun(run: SequentialRun, now = Date.now()): SequentialRun {
  const current = run.steps[run.currentStepIndex];
  const steps = current && (current.status === "running" || current.status === "ready_to_send" || current.status === "pending")
    ? replaceStep(run.steps, current.id, {
        ...current,
        status: "cancelled",
        error: undefined,
      })
    : run.steps;
  return {
    ...withDerivedStatus({ ...run, updatedAtUnixMs: now, steps }, now),
    status: "stopped",
    updatedAtUnixMs: now,
  };
}

export function retrySequentialStep(
  run: SequentialRun,
  sessions: SequentialSessionView[],
  liveSessionIds: ReadonlySet<string>,
  activity: Record<string, SequentialActivity>,
  prompt: string,
  now = Date.now(),
): { run: SequentialRun; error?: SequentialStartError } {
  const current = run.steps[run.currentStepIndex];
  if (!current || current.status === "running" || current.status === "succeeded" || current.status === "pending") {
    return {
      run,
      error: { code: "invalid_recipe", message: "Only a failed, cancelled, skipped, partial, or recovery-required step can be retried." },
    };
  }
  const gate = revalidateCurrentStep(run, sessions, liveSessionIds, activity);
  if (gate.error) return gate;
  return {
    run: bindPreparedPrompt({
      ...gate.run,
      steps: replaceStep(gate.run.steps, current.id, {
        ...gate.run.steps[run.currentStepIndex],
        status: "ready_to_send",
        turnId: undefined,
        error: undefined,
      }),
    }, prompt, now),
  };
}

export function resumeSequentialRun(
  run: SequentialRun,
  sessions: SequentialSessionView[],
  liveSessionIds: ReadonlySet<string>,
  activity: Record<string, SequentialActivity>,
  turnOutcomes: Record<string, { status: TurnStatus; hadProtocolError?: boolean }> = {},
  now = Date.now(),
): SequentialRun {
  let next = run;
  const current = run.steps[run.currentStepIndex];
  if (current?.status === "running" && current.turnId) {
    const outcome = turnOutcomes[current.turnId];
    if (outcome) {
      next = applySequentialTurnCompleted(next, current.sessionId, current.turnId, outcome.status, outcome.hadProtocolError === true, now);
    } else if (activity[current.sessionId] === "running" || activity[current.sessionId] === "waiting_approval") {
      return withDerivedStatus(next, now);
    } else {
      // Its outcome is unknown, so it waits for the user's retry, skip or
      // stop: no gate clears it, now that a session need not be running to
      // take a step.
      return withDerivedStatus({
        ...next,
        updatedAtUnixMs: now,
        steps: replaceStep(next.steps, current.id, {
          ...current,
          status: "recovery_required",
          error: "The in-flight step did not complete across restart. Retry, skip, or stop.",
        }),
      }, now);
    }
  }
  const gate = revalidateCurrentStep(next, sessions, liveSessionIds, activity);
  return gate.run;
}

export function revalidateCurrentStep(
  run: SequentialRun,
  sessions: SequentialSessionView[],
  liveSessionIds: ReadonlySet<string>,
  activity: Record<string, SequentialActivity>,
  now = Date.now(),
): { run: SequentialRun; error?: SequentialStartError } {
  if (run.status === "completed" || run.status === "stopped") return { run };
  const current = run.steps[run.currentStepIndex];
  if (!current || (TERMINAL_STEP.has(current.status) && current.status !== "partial_failed" && current.status !== "cancelled" && current.status !== "failed")) {
    return { run: withDerivedStatus(run, now) };
  }
  if (current.status === "running") return { run: withDerivedStatus(run, now) };
  const session = sessions.find((item) => item.sessionId === current.sessionId);
  if (!session) {
    const error: SequentialStartError = { code: "missing_session", message: "A recipe session is no longer in Synchord history. Rebind the recipe or skip this step." };
    return { run: markRecovery(run, current.id, error.message, now), error };
  }
  if (session.workspacePath !== current.workspacePath) {
    const error: SequentialStartError = { code: "stale_workspace", message: "This step's workspace path changed since the run was prepared. Rebind or skip before sending." };
    return { run: markRecovery(run, current.id, error.message, now), error };
  }
  const gate = sendGate(session, liveSessionIds, activity, sessions);
  if (gate) return { run: markRecovery(run, current.id, gate.message, now), error: gate };
  if (current.status === "recovery_required") {
    return {
      run: withDerivedStatus({
        ...run,
        updatedAtUnixMs: now,
        steps: replaceStep(run.steps, current.id, {
          ...current,
          status: run.preparedPrompt?.trim() ? "ready_to_send" : "pending",
          error: undefined,
          workspacePath: session.workspacePath,
        }),
      }, now),
    };
  }
  return {
    run: withDerivedStatus({
      ...run,
      updatedAtUnixMs: now,
      steps: replaceStep(run.steps, current.id, { ...current, workspacePath: session.workspacePath }),
    }, now),
  };
}

export function sharedWorkspaceWarning(
  run: SequentialRun,
  describe: (path: string, roles: SequentialStepRole[]) => string = (path, roles) =>
    `Steps ${roles.join(" → ")} share ${path}. Sequential turns are serialized, but they still write one checkout. Use an isolated worktree when two Agents may modify files.`,
): string | undefined {
  const paths = new Map<string, SequentialRunStep[]>();
  for (const step of run.steps) paths.set(step.workspacePath, [...(paths.get(step.workspacePath) ?? []), step]);
  const shared = [...paths.entries()].find(([, steps]) => new Set(steps.map((step) => step.sessionId)).size > 1);
  if (!shared) return undefined;
  return describe(shared[0], [...new Set(shared[1].map((step) => step.role))]);
}

export function currentSequentialStep(run: SequentialRun): SequentialRunStep | undefined {
  return run.steps[run.currentStepIndex];
}

export function sequentialPromptSource(run: SequentialRun): SequentialRunStep | undefined {
  const current = currentSequentialStep(run);
  if (!current || current.role === "implement") return undefined;
  if (current.role === "review") {
    return [...run.steps].reverse().find((step) => step.role === "implement" && step.status === "succeeded")
      ?? run.steps.find((step) => step.role === "implement");
  }
  return [...run.steps].reverse().find((step) => step.role === "review" && step.status === "succeeded")
    ?? [...run.steps].reverse().find((step) => step.role === "implement" && step.status === "succeeded")
    ?? run.steps.find((step) => step.role === "implement");
}

export function buildSequentialStepPrompt(
  run: SequentialRun,
  source?: { agentName: string; sessionId: string; events: SessionEvent[] },
): string {
  const current = currentSequentialStep(run);
  if (!current || current.role === "implement") return run.taskPrompt;
  const reviewSkipped = run.steps.some((step) => step.role === "review" && step.status === "skipped");
  if (current.role === "revise" && reviewSkipped && (!source || run.steps.find((step) => step.sessionId === source.sessionId)?.role !== "review")) {
    return skippedReviewRevisePrompt(run.taskPrompt);
  }
  if (!source) return skippedReviewRevisePrompt(run.taskPrompt);
  const sourceWorkspace = run.steps.find((step) => step.sessionId === source.sessionId)?.workspacePath;
  return current.role === "review"
    ? reviewHandoffPrompt(source.agentName, source.sessionId, source.events, sourceWorkspace)
    : reviseHandoffPrompt(source.agentName, source.sessionId, source.events, sourceWorkspace);
}

export function mapTurnOutcome(status: TurnStatus, hadProtocolError: boolean): SequentialStepStatus {
  if (status === "cancelled") return "cancelled";
  if (status === "failed") return "failed";
  if (status === "completed" && hadProtocolError) return "partial_failed";
  if (status === "completed") return "succeeded";
  return "running";
}

export function deriveSequentialRunStatus(run: Pick<SequentialRun, "steps" | "currentStepIndex" | "status">): SequentialRunStatus {
  if (run.status === "stopped") return "stopped";
  const steps = run.steps;
  if (steps.some((step) => step.status === "running")) return "running";
  if (steps.some((step) => step.status === "recovery_required")) return "recovery_required";
  const current = steps[run.currentStepIndex];
  if (current?.status === "ready_to_send" || current?.status === "pending") return "ready_to_send";
  const allTerminal = steps.every((step) => TERMINAL_STEP.has(step.status));
  if (allTerminal) {
    if (steps.every((step) => step.status === "succeeded")) return "completed";
    return "partial_failed";
  }
  if (current && (current.status === "failed" || current.status === "partial_failed" || current.status === "cancelled")) {
    return current.status === "cancelled" ? "failed" : current.status === "partial_failed" ? "partial_failed" : "failed";
  }
  return "ready_to_send";
}

export function toSessionViews(sessions: DurableSession[]): SequentialSessionView[] {
  return sessions.map((session) => ({ sessionId: session.sessionId, workspacePath: session.workspacePath }));
}

function sendGate(
  session: SequentialSessionView,
  liveSessionIds: ReadonlySet<string>,
  activity: Record<string, SequentialActivity>,
  allSessions: SequentialSessionView[],
): SequentialStartError | undefined {
  // A session whose Agent is not running starts it when the step is sent; saving a recipe still starts nothing.
  const own = liveSessionIds.has(session.sessionId) ? activity[session.sessionId] : undefined;
  if (own === "running" || own === "waiting_approval") {
    return { code: "peer_running", message: "This session already has an active turn. Wait, cancel it, or skip this step." };
  }
  if (own === "exited") {
    return { code: "not_live", message: "This session's Agent process has exited. Reopen it before sending." };
  }
  const peer = allSessions.find((candidate) => (
    candidate.sessionId !== session.sessionId
    && candidate.workspacePath === session.workspacePath
    && liveSessionIds.has(candidate.sessionId)
    && (activity[candidate.sessionId] === "running" || activity[candidate.sessionId] === "waiting_approval")
  ));
  if (peer) {
    return { code: "peer_running", message: "Another live session is already running a turn in this workspace. Sequential steps never overlap modifying turns on one checkout." };
  }
  return undefined;
}

function markRecovery(run: SequentialRun, stepId: string, message: string, now: number): SequentialRun {
  const step = run.steps.find((item) => item.id === stepId);
  if (!step) return run;
  return withDerivedStatus({
    ...run,
    updatedAtUnixMs: now,
    steps: replaceStep(run.steps, stepId, { ...step, status: "recovery_required", error: message }),
  }, now);
}

function withDerivedStatus(run: SequentialRun, now: number): SequentialRun {
  return { ...run, updatedAtUnixMs: now, status: deriveSequentialRunStatus(run) };
}

function replaceStep(steps: SequentialRunStep[], id: string, next: SequentialRunStep): SequentialRunStep[] {
  return steps.map((step) => step.id === id ? next : step);
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

export function validDocument(value: unknown): value is RunsDocument {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  if (Object.keys(record).some((key) => !["schemaVersion", "activeRunId", "runs"].includes(key))) return false;
  if (record.schemaVersion !== 1 || !validRuns(record.runs)) return false;
  if (record.activeRunId !== undefined && (typeof record.activeRunId !== "string" || record.activeRunId.length === 0 || record.activeRunId.length > 80)) {
    return false;
  }
  return record.activeRunId === undefined || record.runs.some((run) => run.id === record.activeRunId);
}

function validRuns(value: unknown): value is SequentialRun[] {
  return Array.isArray(value) && value.length <= MAX_RUNS && value.every(validRun);
}

function validRun(value: unknown): value is SequentialRun {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  const allowed = ["id", "recipeId", "recipeName", "createdAtUnixMs", "updatedAtUnixMs", "currentStepIndex", "status", "taskPrompt", "preparedPrompt", "preparedStepId", "steps"];
  if (Object.keys(record).some((key) => !allowed.includes(key))) return false;
  if (typeof record.id !== "string" || record.id.length === 0 || record.id.length > 80) return false;
  if (typeof record.recipeId !== "string" || record.recipeId.length === 0 || record.recipeId.length > 80) return false;
  if (typeof record.recipeName !== "string" || record.recipeName.length === 0 || record.recipeName.length > 80) return false;
  if (!Number.isSafeInteger(record.createdAtUnixMs) || !Number.isSafeInteger(record.updatedAtUnixMs)) return false;
  if (!Number.isSafeInteger(record.currentStepIndex) || (record.currentStepIndex as number) < 0) return false;
  if (!SEQUENTIAL_RUN_STATUSES.includes(record.status as SequentialRunStatus)) return false;
  if (typeof record.taskPrompt !== "string" || record.taskPrompt.length === 0 || byteLength(record.taskPrompt) > MAX_PROMPT_BYTES) return false;
  if (record.preparedPrompt !== undefined && (typeof record.preparedPrompt !== "string" || byteLength(record.preparedPrompt) > MAX_PROMPT_BYTES)) return false;
  if (record.preparedStepId !== undefined && (typeof record.preparedStepId !== "string" || record.preparedStepId.length === 0 || record.preparedStepId.length > 80)) return false;
  if (!Array.isArray(record.steps) || record.steps.length < 2 || record.steps.length > 8) return false;
  if ((record.currentStepIndex as number) >= record.steps.length) return false;
  return record.steps.every(validRunStep);
}

function validRunStep(value: unknown): value is SequentialRunStep {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  const allowed = ["id", "role", "sessionId", "workspacePath", "status", "turnId", "error"];
  if (Object.keys(record).some((key) => !allowed.includes(key))) return false;
  return typeof record.id === "string" && record.id.length > 0 && record.id.length <= 80
    && (record.role === "implement" || record.role === "review" || record.role === "revise")
    && typeof record.sessionId === "string" && record.sessionId.length > 0 && record.sessionId.length <= 128
    && typeof record.workspacePath === "string" && record.workspacePath.length > 0 && record.workspacePath.length <= 4096
    && SEQUENTIAL_STEP_STATUSES.includes(record.status as SequentialStepStatus)
    && (record.turnId === undefined || (typeof record.turnId === "string" && record.turnId.length > 0 && record.turnId.length <= 128))
    && (record.error === undefined || (typeof record.error === "string" && record.error.length > 0 && record.error.length <= 1024));
}
