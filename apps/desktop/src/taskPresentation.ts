import type { SessionTask } from "./generated/SessionTask";

/**
 * What a background task is and how it stands, for the quiet list the
 * desktop's Background view and the phone's Tasks page share (one row a task, its state by a small mark and its
 * colour, a command in one quiet mono line). A command is not an Agent: only
 * a subagent wears the robot.
 */
export type TaskKind = "command" | "subagent" | "workflow" | "schedule";
export type TaskState = "running" | "done" | "failed" | "stopped" | "waiting" | "unknown";

/** From what the Agent reported, verbatim kinds first; a task that speaks for itself is a subagent. */
export function taskKind(task: Pick<SessionTask, "kind" | "workflowName" | "acceptsMessages" | "model" | "reasoningEffort">): TaskKind {
  const kind = (task.kind ?? "").toLowerCase();
  if (kind === "loop") return "schedule";
  if (kind.includes("workflow") || task.workflowName) return "workflow";
  if (kind.includes("agent") || kind === "subagent" || task.acceptsMessages || task.model || task.reasoningEffort) return "subagent";
  return "command";
}

const DONE = new Set(["completed", "complete", "success", "succeeded", "done", "finished", "exited"]);
const FAILED = new Set(["failed", "failure", "error", "errored", "crashed"]);
const STOPPED = new Set(["killed", "stopped", "cancelled", "canceled", "interrupted", "aborted"]);
const WAITING = new Set(["pending", "waitingapproval", "paused", "scheduled", "queued"]);

/**
 * How it stands. Running is what the service observes live; otherwise the
 * Agent's last status, an exit code or an error says it: a stop is a stop
 * though the Agent words it as an error ("Child task cancelled"), and a
 * command that completed with a failing exit code failed. Nothing reported
 * is unknown, never done.
 */
export function taskState(task: Pick<SessionTask, "status" | "exitCode" | "error">, running: boolean): TaskState {
  if (running) return "running";
  const status = (task.status ?? "").toLowerCase();
  const failingExit = task.exitCode !== undefined && task.exitCode !== 0;
  if (FAILED.has(status)) return "failed";
  if (STOPPED.has(status)) return "stopped";
  if (DONE.has(status)) return failingExit ? "failed" : "done";
  if (task.error || failingExit) return "failed";
  if (task.exitCode === 0) return "done";
  if (WAITING.has(status)) return "waiting";
  return "unknown";
}

/** A duration as a row says it: seconds, minutes, hours. */
export function shortDuration(ms: number, words: { seconds: (n: number) => string; minutes: (n: number) => string; hours: (n: number) => string }): string {
  const seconds = Math.max(0, Math.round(ms / 1000));
  if (seconds < 60) return words.seconds(seconds);
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return words.minutes(minutes);
  return words.hours(Math.round(minutes / 6) / 10);
}
