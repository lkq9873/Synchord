import { dismisses, onConnection, sameRequest, type RequestKeys } from "./agentdRequests";
import type { DurableSession } from "./generated/DurableSession";
import type { ApprovalRequest } from "./generated/ApprovalRequest";
import type { SessionEvent } from "./generated/SessionEvent";
import type { RpcId } from "./rpc";

export interface PendingApproval extends RequestKeys {
  rpcId: RpcId;
  request: ApprovalRequest;
}

export function shouldRenderSessionEvent(
  activeSessionId: string | undefined,
  event: SessionEvent,
): boolean {
  return activeSessionId !== undefined && activeSessionId === event.sessionId;
}

/** The queue with `pending` in it once, and without what an ended
 *  connection asked: a reconnected service reuses RPC ids. `liveConnections`:
 *  every connection live when it came, where the host runs two services. */
export function enqueueApproval(
  queue: PendingApproval[],
  pending: PendingApproval,
  liveConnections: string | undefined = pending.connectionId,
): PendingApproval[] {
  const live = onConnection(queue, liveConnections);
  return live.some((item) => sameRequest(item, pending))
    ? live
    : [...live, pending];
}

/** The approval a dismissal means, if it is queued. */
export function dismissedApproval(
  queue: PendingApproval[],
  dismissal: RequestKeys & { approvalId: string },
): PendingApproval | undefined {
  return queue.find((item) => item.request.approvalId === dismissal.approvalId && dismisses(dismissal, item));
}

export function removeSessionApprovals(
  queue: PendingApproval[],
  sessionId: string,
): {
  remaining: PendingApproval[];
  removed: PendingApproval[];
} {
  return {
    remaining: queue.filter((item) => item.request.sessionId !== sessionId),
    removed: queue.filter((item) => item.request.sessionId === sessionId),
  };
}

/**
 * The saved sessions the rail shows, in the order it shows them.
 *
 * The rule worth naming is the first one: an archived session is hidden by
 * default, but a search finds it. Archiving is "get this out of my way", not
 * "forget this", so a query the user typed outranks it -- and `showArchived`
 * only has to force the default view, not the searched one.
 *
 * Favourites first, then most recently updated, so starring is a promotion
 * rather than a separate list.
 */
export function visibleSavedSessions(
  sessions: DurableSession[],
  query: string,
  showArchived: boolean,
): DurableSession[] {
  const needle = query.trim().toLocaleLowerCase();
  return sessions
    .filter((saved) => {
      // A saved side chat is its conversation's, listed in that one's side
      // chat tab, not a conversation of its own.
      if (saved.attachedToSessionId) return false;
      if (saved.archived && !showArchived && !needle) return false;
      if (!needle) return true;
      return [saved.title, saved.workspacePath, saved.agent, saved.agentVersion]
        .join(" ")
        .toLocaleLowerCase()
        .includes(needle);
    })
    .sort(
      (left, right) =>
        Number(right.favorite) - Number(left.favorite) ||
        right.updatedAtUnixMs - left.updatedAtUnixMs,
    );
}
