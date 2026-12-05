/**
 * A conversation's background work, as the mark beside the composer shows it
 * and the background view lists it: its own background tasks, and the members
 * of a team it leads. Moved out of the conversation column, after Claude's and Codex's desktops.
 */
import type { SessionTask } from "./generated/SessionTask";
import type { SessionTasks } from "./generated/SessionTasks";
import type { SessionTeam } from "./generated/SessionTeam";
import { activeBackgroundCount } from "./sessionTasks";
import { keptShelfRecord, readShelfRecord, shelveTasks, type ShelfRecord } from "./taskShelf";
import { activeHeads } from "./teamPresentation";

export interface BackgroundSummary {
  /** Background tasks and members at work now. */
  running: number;
  /** Failures the user has not looked at yet: task ids and member sessions. */
  failed: string[];
  /** Members waiting for the user: an approval or a question. */
  waiting: string[];
  /** Whether the background view has anything left to list, once the cleared are set aside. */
  any: boolean;
}

/** Stopping is the user's or the Agent's choice, not a failure. */
const TASK_FAILED = new Set(["failed", "error"]);

/** What the Agents call a command they run: Antigravity, Grok Build and Muse Code, and Claude Code. */
const COMMAND_KINDS = new Set(["command", "bash", "shell", "local_bash"]);

/**
 * A command run in the background. Its exit is its Agent's to read, and the
 * Agent hears when it ends (Antigravity even starts a turn of its own). So the
 * view lists the exit code, but a non-zero one is not raised as a failure.
 * Antigravity sends every command that outlasts its wait to the background.
 * A check that failed there kept the warning up long after the work was done. Codex's processes carry no kind, only a folder.
 */
export function isBackgroundCommand(task: SessionTask): boolean {
  return COMMAND_KINDS.has(task.kind ?? "") || task.exitCode !== undefined || (task.kind === undefined && task.cwd !== undefined);
}

/** The work handed off that failed, by id: subagents, workflows and members; not commands. */
export function backgroundFailures(tasks: SessionTasks | undefined, team: SessionTeam | undefined): string[] {
  const failedTasks = (tasks?.items ?? [])
    .filter((task) => !isBackgroundCommand(task) && TASK_FAILED.has(task.status ?? ""))
    .map((task) => `task:${task.id}`);
  const failedMembers = (team?.heads ?? [])
    .filter((head) => head.status === "failed" || head.status === "interrupted")
    .map((head) => `member:${head.sessionId}`);
  return [...failedTasks, ...failedMembers];
}

/**
 * What the mark says. `waitingSessions` are conversations with an approval or
 * a question open; `seen` the failures the user has looked at in the view;
 * `cleared` the tasks cleared from it (`taskShelf`).
 */
export function summarizeBackground(
  tasks: SessionTasks | undefined,
  team: SessionTeam | undefined,
  waitingSessions: ReadonlySet<string>,
  seen: ReadonlySet<string>,
  cleared: ReadonlySet<string> = new Set(),
): BackgroundSummary {
  const members = activeHeads(team);
  const failed = backgroundFailures(tasks, team).filter((id) => !seen.has(id));
  const shelf = shelveTasks(tasks, { observed: Boolean(tasks?.observing), raised: new Set(failed), cleared });
  return {
    running: activeBackgroundCount(tasks) + members.length,
    failed,
    waiting: members.filter((head) => waitingSessions.has(head.sessionId)).map((head) => head.sessionId),
    any: !shelf.empty || Boolean(team?.heads.length),
  };
}

/**
 * The mark shows while the conversation has anything in the background view:
 * quiet once all of it finished, busy while something runs, a warning while
 * something needs the user. It hid once nothing ran, and the user took it for
 * missing; it hides once what finished is cleared and nothing is
 * left to see.
 */
export function markShown(summary: BackgroundSummary): boolean {
  return summary.any || summary.running > 0 || summary.failed.length > 0 || summary.waiting.length > 0;
}

const SEEN_FAILURES = "synchord.desktop.seenBackgroundFailures.v1";
/** The conversations whose looked-at failures are kept, the latest looked at last. */
const SEEN_KEPT = 200;

/**
 * The failures this viewer has looked at, by conversation, as they were last
 * left. Kept in this browser only, as a convenience: without it, every start
 * of the app raised again a failure already read, and the background entry
 * came and went with nothing new behind it. Absent
 * where storage is absent.
 */
export function loadSeenFailures(): Record<string, string[]> {
  try {
    const parsed: unknown = JSON.parse(globalThis.localStorage?.getItem(SEEN_FAILURES) ?? "{}");
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    return Object.fromEntries(Object.entries(parsed).filter((entry): entry is [string, string[]] =>
      Array.isArray(entry[1]) && entry[1].every((id) => typeof id === "string")));
  } catch {
    return {};
  }
}

export function saveSeenFailures(seen: Record<string, string[]>): void {
  try {
    const kept = Object.entries(seen).filter(([, ids]) => ids.length > 0).slice(-SEEN_KEPT);
    globalThis.localStorage?.setItem(SEEN_FAILURES, JSON.stringify(Object.fromEntries(kept)));
  } catch { /* the next start raises them once more */ }
}

/** `seen` with one conversation's looked-at failures replaced and moved last. */
export function withSeenFailures(seen: Record<string, string[]>, sessionId: string, failures: string[]): Record<string, string[]> {
  if (failures.every((failure) => seen[sessionId]?.includes(failure))) return seen;
  return { ...Object.fromEntries(Object.entries(seen).filter(([id]) => id !== sessionId)), [sessionId]: failures };
}

const CLEARED_TASKS = "synchord.desktop.clearedBackgroundTasks.v1";

/**
 * The tasks this viewer cleared from the background view, by conversation
 * (`taskShelf`). Kept in this browser only, like the failures
 * looked at: the phone keeps its own.
 */
export function loadClearedTasks(): ShelfRecord {
  try {
    return readShelfRecord(JSON.parse(globalThis.localStorage?.getItem(CLEARED_TASKS) ?? "{}"));
  } catch {
    return {};
  }
}

export function saveClearedTasks(cleared: ShelfRecord): void {
  try {
    globalThis.localStorage?.setItem(CLEARED_TASKS, JSON.stringify(keptShelfRecord(cleared)));
  } catch { /* they are listed again at the next start */ }
}
