import type { RpcId } from "./desktopHostContract";

/**
 * What the desktop host adds to an approval or a question it also offers a
 * paired phone: its own id for the request, and the service
 * connection the request came on. A numeric RPC id is reused after a
 * reconnect; these are not, so an answer carrying them cannot settle another
 * request, and a dismissal carrying them removes exactly the dialog it means.
 * A host that shares nothing sends neither, and everything works by RPC id as
 * it did.
 */
export interface RequestKeys {
  requestId?: string;
  connectionId?: string;
}

/** The keys of a request or a dismissal, or nothing when its host sent none. */
export function requestKeys(source: unknown): RequestKeys | undefined {
  const value = source as RequestKeys | null | undefined;
  if (typeof value?.requestId !== "string" || !value.requestId) return undefined;
  return { requestId: value.requestId, ...(typeof value.connectionId === "string" && value.connectionId ? { connectionId: value.connectionId } : {}) };
}

/** Whether two queued requests are one: by the host's id when both have it,
 *  else by the RPC id on the same connection. */
export function sameRequest(left: RequestKeys & { rpcId: RpcId }, right: RequestKeys & { rpcId: RpcId }): boolean {
  if (left.requestId && right.requestId) return left.requestId === right.requestId;
  return left.rpcId === right.rpcId && (!left.connectionId || !right.connectionId || left.connectionId === right.connectionId);
}

/**
 * The queue without what an ended connection asked: nobody waits for it.
 * `live`: the connection a request came on, or with two services every live
 * one joined by "+" (the host's generation), so that one service's request
 * does not take the other's waiting ones for an ended connection's.
 */
export function onConnection<T extends RequestKeys>(queue: T[], live: string | null | undefined): T[] {
  if (!live) return queue;
  const alive = new Set(live.split("+").filter(Boolean));
  if (queue.every((item) => !item.connectionId || alive.has(item.connectionId))) return queue;
  return queue.filter((item) => !item.connectionId || alive.has(item.connectionId));
}

/** The connections live when a request was sent: every one the host named (two services), else its own. */
export function liveConnectionsOf(event: unknown): string | undefined {
  const value = event as { liveConnections?: unknown; connectionId?: unknown } | null | undefined;
  if (typeof value?.liveConnections === "string" && value.liveConnections) return value.liveConnections;
  return typeof value?.connectionId === "string" && value.connectionId ? value.connectionId : undefined;
}

/** Whether a dismissal means this queued request: its key when both carry
 *  one, else its domain id alone, as before the host shared requests. */
export function dismisses(dismissal: RequestKeys, queued: RequestKeys): boolean {
  return !dismissal.requestId || !queued.requestId || dismissal.requestId === queued.requestId;
}

/**
 * Whether an answer was refused only because nothing waits for it any more:
 * the phone answered first, or the Agent withdrew the request. The host
 * settles those itself, so a refusal sent after one is not an error to show.
 */
export function alreadySettled(cause: unknown): boolean {
  return /no longer pending/i.test(cause instanceof Error ? cause.message : String(cause));
}
