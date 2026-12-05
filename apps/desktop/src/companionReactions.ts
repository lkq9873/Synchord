import type { CompanionSessionState, MachineAllowance, MachineSessionStatus } from "./machineStatus";

/**
 * What the companion says on its own:
 * a line over its head when a conversation it is shown starts waiting, ends,
 * or fails; how long each has been at it; and when it may doze. It reads only
 * the status the host publishes, as the rest of the companion does.
 */

/** What the companion remembers of a conversation, to say what changed. */
export interface TrackedSession {
  state: CompanionSessionState;
  /** When it took its present state. */
  since: number;
  /** When its Agent last began working; kept through an approval. */
  workingSince?: number;
}

/** What it says: of a conversation, of an account, or of what was just done to it. */
export type BubbleKind = "approval" | "completed" | "error" | "allowance" | "note";

export interface CompanionBubble {
  id: string;
  /** The conversation it is about; an allowance is an account's, not one's. */
  sessionId?: string;
  kind: BubbleKind;
  displayName: string;
  title: string;
  /** Whole minutes the Agent worked before it finished, said when long. */
  workedMinutes?: number;
  /** How much of an allowance is used, said once it is nearly or all gone. */
  usedPercent?: number;
}

const WORKING: ReadonlySet<CompanionSessionState> = new Set(["thinking", "tool"]);
/** A finish worth more than "done": the Agent worked this long. */
export const LONG_WORK_MS = 5 * 60_000;
/**
 * A task run this long changes an AI 娘 into her Agent form, kept to its end
 * (short tasks stay her thinking and working loops).
 */
export const CHANGE_AFTER_MS = 2 * 60_000;
/** A wave for the pointer at most this often: passing her again and again, it had her wave each time. */
export const WAVE_EVERY_MS = 30_000;

/** When the longest task at work began, approvals in it included; undefined with none at work. */
export function workingSince(tracked: ReadonlyMap<string, TrackedSession>): number | undefined {
  let earliest: number | undefined;
  for (const session of tracked.values()) {
    if (session.workingSince !== undefined && (earliest === undefined || session.workingSince < earliest)) earliest = session.workingSince;
  }
  return earliest;
}

export function isWorking(state: CompanionSessionState): boolean {
  return WORKING.has(state);
}

/**
 * The conversations as now shown, against what was remembered: what to
 * remember next, and the lines to say. A conversation first seen says
 * nothing, so opening the companion does not replay what already happened.
 */
export function trackSessions(
  previous: ReadonlyMap<string, TrackedSession>,
  sessions: readonly MachineSessionStatus[],
  now: number,
): { tracked: Map<string, TrackedSession>; bubbles: CompanionBubble[] } {
  const tracked = new Map<string, TrackedSession>();
  const bubbles: CompanionBubble[] = [];
  for (const session of sessions) {
    const before = previous.get(session.sessionId);
    const changed = !before || before.state !== session.state;
    let workingSince = before?.workingSince;
    if (isWorking(session.state)) workingSince ??= now;
    if (before && changed) {
      const base = { id: `${session.sessionId}:${now}`, sessionId: session.sessionId, displayName: session.displayName, title: session.title };
      if (session.state === "approval") bubbles.push({ ...base, kind: "approval" });
      else if (session.state === "error") bubbles.push({ ...base, kind: "error" });
      else if (session.state === "completed" && before.workingSince !== undefined) {
        const worked = now - before.workingSince;
        bubbles.push({ ...base, kind: "completed", ...(worked >= LONG_WORK_MS ? { workedMinutes: Math.floor(worked / 60_000) } : {}) });
      }
    }
    if (!isWorking(session.state) && session.state !== "approval") workingSince = undefined;
    tracked.set(session.sessionId, { state: session.state, since: changed ? now : before.since, ...(workingSince !== undefined ? { workingSince } : {}) });
  }
  return { tracked, bubbles };
}

/** The shares of an allowance worth saying: nearly used, used up. */
const ALLOWANCE_LEVELS = [80, 100] as const;

function allowanceLevel(usedPercent: number): number {
  return ALLOWANCE_LEVELS.filter((level) => usedPercent >= level).at(-1) ?? 0;
}

/**
 * Each Agent's allowance against the level already said: a line when one
 * reaches 80% or runs out. The first status the companion is shown is where
 * it starts from, so opening it says nothing old; one that resets is said
 * again the next time.
 */
export function trackAllowances(
  previous: ReadonlyMap<string, number> | undefined,
  allowances: readonly MachineAllowance[],
  now: number,
): { said: Map<string, number>; bubbles: CompanionBubble[] } {
  const said = new Map<string, number>();
  const bubbles: CompanionBubble[] = [];
  for (const allowance of allowances) {
    const level = allowanceLevel(allowance.usedPercent);
    if (previous && level > (previous.get(allowance.agent) ?? 0)) {
      bubbles.push({ id: `${allowance.agent}:${now}`, kind: "allowance", displayName: allowance.displayName, title: allowance.label, usedPercent: allowance.usedPercent });
    }
    said.set(allowance.agent, level);
  }
  // An account not read this time keeps what was said of it.
  for (const [agent, level] of previous ?? []) if (!said.has(agent)) said.set(agent, level);
  return { said, bubbles };
}

/** Seconds without input before the companion dozes, and at night. */
export const DOZE_AFTER_SECONDS = 10 * 60;
export const DOZE_AT_NIGHT_AFTER_SECONDS = 2 * 60;

/**
 * Whether the companion may doze: nobody has touched the computer for a
 * while (less at night), and no Agent it shows is at work or waiting.
 */
export function mayDoze(sessions: readonly MachineSessionStatus[], idleSeconds: number | undefined, now: number): boolean {
  if (idleSeconds === undefined) return false;
  if (sessions.some((session) => isWorking(session.state) || session.state === "approval")) return false;
  const hour = new Date(now).getHours();
  return idleSeconds >= (hour < 6 ? DOZE_AT_NIGHT_AFTER_SECONDS : DOZE_AFTER_SECONDS);
}
