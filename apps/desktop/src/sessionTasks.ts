import type { SessionEvent } from "./generated/SessionEvent";
import type { SessionSnapshot } from "./generated/SessionSnapshot";
import type { SessionTasks } from "./generated/SessionTasks";

/** Only events newer than the snapshot can replace its compacted task state. */
export function projectSessionTasks(snapshot: SessionSnapshot | undefined, events: readonly SessionEvent[]): SessionTasks | undefined {
  if (!snapshot) return undefined;
  let tasks = snapshot.tasks;
  for (const event of events) {
    if (event.sessionId !== snapshot.sessionId || event.seq <= snapshot.seq) continue;
    if (event.event.type === "tasks_changed") tasks = event.event.tasks;
    if (event.event.type === "agent_exited" && tasks) tasks = { ...tasks, observing: false, liveBackground: [] };
  }
  return tasks;
}

export function activeBackgroundCount(tasks: SessionTasks | undefined): number {
  return tasks?.observing ? tasks.liveBackground.filter((task) => !task.ambient).length : 0;
}

/** Statuses a task reports once it has ended. Muse Code's endings are its own words. */
const ENDED = ["completed", "failed", "stopped", "killed", "cancelled", "rejected", "timedOut"];

export function backgroundableTools(tasks: SessionTasks | undefined, turnId: string | undefined): Set<string> {
  return new Set(tasks?.observing && turnId ? tasks.items.filter((task) =>
    task.originTurnId === turnId && task.toolCallId && task.backgrounded === false
    && !ENDED.includes(task.status ?? "")
    && !tasks.liveBackground.some((live) => live.id === task.id),
  ).map((task) => task.toolCallId!) : []);
}

/**
 * Tools running in the background now, by tool call id, each with its task id:
 * a tool that outlives its turn (Muse Code's) shows it there, with Stop.
 */
export function toolsInBackground(tasks: SessionTasks | undefined): Map<string, string> {
  if (!tasks?.observing) return new Map();
  const live = new Set(tasks.liveBackground.map((task) => task.id));
  return new Map(tasks.items.filter((task) => task.toolCallId && live.has(task.id)).map((task) => [task.toolCallId!, task.id]));
}

/**
 * The commands running in a turn, by tool call id. Grok Build moves a running
 * command to the background by its tool call (`_x.ai/terminal/background`,
 * its Ctrl+B): the command is among its tasks only once it has moved, so its
 * button is on the command itself. A later event
 * of a tool may leave out its kind and detail, so either one, once seen,
 * makes it a command.
 */
export function runningCommandTools(events: readonly SessionEvent[], turnId: string | undefined): string[] {
  if (!turnId) return [];
  const status = new Map<string, string>();
  const commands = new Set<string>();
  for (const sessionEvent of events) {
    if (sessionEvent.turnId !== turnId || sessionEvent.event.type !== "tool_call") continue;
    status.set(sessionEvent.event.tool_call_id, sessionEvent.event.status);
    if (sessionEvent.event.kind === "execute" || sessionEvent.event.detail?.type === "command") commands.add(sessionEvent.event.tool_call_id);
  }
  return [...commands].filter((id) => status.get(id) === "in_progress" || status.get(id) === "pending");
}
