import type { SessionTask } from "./generated/SessionTask";
import type { SessionTasks } from "./generated/SessionTasks";

/**
 * A conversation's background tasks as their list shows them, on the
 * desktop's Background view and the phone's Tasks page alike (after Claude's desktop): what is at work, held for the person
 * or failed unseen on top; the rest under Completed, folded, until the person
 * clears them from the list. Clearing is the device's own and takes them off
 * the list only: the conversation keeps its record, nothing is stopped, and
 * whatever finishes next is listed. A cleared task comes back only by being at
 * hand again -- run again, held, or failed.
 */

/** A task's key on the shelf; the background failures use the same. */
export const taskKey = (id: string) => `task:${id}`;

/**
 * The key of the Agent's last word on its background work
 * (`SessionTasks.lastMessage`: Claude Code's answer to a finished task's
 * notice), which goes with the finished tasks when they are cleared. A new
 * word is listed again.
 */
export function updateKey(text: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < text.length; index++) hash = Math.imul(hash ^ text.charCodeAt(index), 0x01000193);
  return `update:${text.length}:${(hash >>> 0).toString(16)}`;
}

export interface ShelvedTasks {
  /** Tasks the service lists as live; empty where it is not observed. */
  live: ReadonlySet<string>;
  /** At work, held for the person, or failed unseen: at work first, then the newest. */
  atHand: SessionTask[];
  /** The rest that are not cleared, the newest first. */
  finished: SessionTask[];
  /** The Agent's last word on its tasks, unless cleared. */
  update?: string;
  /** What Clear takes off the list: the finished tasks and the Agent's word. */
  clearable: string[];
  /** Cleared ones at hand again, which the list forgets it cleared. */
  returned: string[];
  /** Nothing to list: no task, no word, no error. */
  empty: boolean;
}

/**
 * The tasks of one conversation, in their two parts. `observed` says the live
 * set can be trusted (the Agent runs and the device follows it); `raised` are
 * the failures the person has not looked at, by `taskKey`; `cleared` the keys
 * cleared from this device's list.
 */
export function shelveTasks(tasks: SessionTasks | null | undefined, { observed, raised = new Set(), cleared = new Set() }: {
  observed: boolean; raised?: ReadonlySet<string>; cleared?: ReadonlySet<string>;
}): ShelvedTasks {
  const live = new Set(observed && tasks ? tasks.liveBackground.map((task) => task.id) : []);
  const items: SessionTask[] = [...tasks?.items ?? []];
  for (const task of tasks?.liveBackground ?? []) {
    if (!items.some((item) => item.id === task.id)) items.push({ id: task.id, description: task.description, ambient: task.ambient, backgrounded: true });
  }
  // At work first, then the newest.
  items.reverse().sort((a, b) => Number(live.has(b.id)) - Number(live.has(a.id)));
  // A held workflow is not live; the service says when it runs on.
  const atHand = items.filter((task) => live.has(task.id) || (observed && task.resumable) || raised.has(taskKey(task.id)));
  const finished = items.filter((task) => !atHand.includes(task) && !cleared.has(taskKey(task.id)));
  const update = tasks?.lastMessage && !cleared.has(updateKey(tasks.lastMessage)) ? tasks.lastMessage : undefined;
  return {
    live, atHand, finished, update,
    clearable: [...finished.map((task) => taskKey(task.id)), ...update ? [updateKey(update)] : []],
    returned: atHand.map((task) => taskKey(task.id)).filter((key) => cleared.has(key)),
    empty: !atHand.length && !finished.length && !update && !tasks?.observationError,
  };
}

/** Keys by conversation, the latest changed last. */
export type ShelfRecord = Record<string, string[]>;
/** Conversations kept; the latest changed stay. */
const KEPT_CONVERSATIONS = 100;
/** Keys kept a conversation; the latest cleared stay. */
const KEPT_KEYS = 300;

/** A stored record as far as it holds keys by conversation; anything else is dropped. */
export function readShelfRecord(value: unknown): ShelfRecord {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {};
  return Object.fromEntries(Object.entries(value).filter((entry): entry is [string, string[]] =>
    Array.isArray(entry[1]) && entry[1].every((key) => typeof key === "string")));
}

/** The record as it is kept: the latest conversations, none empty. */
export function keptShelfRecord(record: ShelfRecord): ShelfRecord {
  return Object.fromEntries(Object.entries(record).filter(([, keys]) => keys.length > 0).slice(-KEPT_CONVERSATIONS));
}

/** `record` with `keys` added to one conversation's, which moves last; the same record when none is new. */
export function withShelfKeys(record: ShelfRecord, sessionId: string, keys: readonly string[]): ShelfRecord {
  const current = record[sessionId] ?? [];
  const added = keys.filter((key, index) => !current.includes(key) && keys.indexOf(key) === index);
  if (!added.length) return record;
  const rest = Object.fromEntries(Object.entries(record).filter(([id]) => id !== sessionId));
  return keptShelfRecord({ ...rest, [sessionId]: [...current, ...added].slice(-KEPT_KEYS) });
}

/** `record` without `keys` in one conversation's; the same record when it held none of them. */
export function withoutShelfKeys(record: ShelfRecord, sessionId: string, keys: readonly string[]): ShelfRecord {
  const current = record[sessionId] ?? [];
  if (!keys.some((key) => current.includes(key))) return record;
  const left = current.filter((key) => !keys.includes(key));
  const rest = Object.fromEntries(Object.entries(record).filter(([id]) => id !== sessionId));
  return left.length ? { ...rest, [sessionId]: left } : rest;
}
