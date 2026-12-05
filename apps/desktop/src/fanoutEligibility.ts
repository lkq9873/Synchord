import type { DurableSession } from "./generated/DurableSession";
import { isRetiredRoute } from "./agentTransports";

export type FanoutActivity = "ready" | "running" | "waiting_approval" | "exited";

/**
 * The conversations a prompt can go to at once: not archived, not on a
 * retired route, not busy, and in a workspace where no turn runs. One whose
 * Agent is not running counts, because sending starts it; the dialog
 * takes at most one per workspace, so the turns never share a checkout.
 */
export function eligibleFanoutSessions(
  sessions: DurableSession[],
  liveSessionIds: Set<string>,
  activity: Record<string, FanoutActivity>,
): DurableSession[] {
  const live = (id: string) => liveSessionIds.has(id);
  const busy = (id: string) => live(id) && (activity[id] === "running" || activity[id] === "waiting_approval");
  const busyPaths = new Set(sessions.filter((session) => busy(session.sessionId)).map((session) => session.workspacePath));
  return sessions.filter((session) => !session.archived
    && !isRetiredRoute(session.agent, session.transport)
    && !busyPaths.has(session.workspacePath)
    && !(live(session.sessionId) && activity[session.sessionId] === "exited"));
}

/** Fanning out needs two workspaces to send to. */
export function canOpenFanout(
  sessions: DurableSession[],
  liveSessionIds: Set<string>,
  activity: Record<string, FanoutActivity>,
): boolean {
  return new Set(eligibleFanoutSessions(sessions, liveSessionIds, activity).map((session) => session.workspacePath)).size >= 2;
}
