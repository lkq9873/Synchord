import { useCallback, useEffect, useRef, useState } from "react";
import { alreadySettled, dismisses, liveConnectionsOf, onConnection, requestKeys, type RequestKeys } from "./agentdRequests";
import type { UserInputRequest } from "./generated/UserInputRequest";
import type { UserInputResponse } from "./generated/UserInputResponse";
import { respondAgentdRequest, type AgentdRequestEvent } from "./rpc";
export type PendingInput = { rpcId: AgentdRequestEvent["id"]; request: UserInputRequest } & RequestKeys;
const cancel: UserInputResponse = { action: "cancel", values: {} };
/**
 * The questions Agents ask, one answered at a time. Each keeps the keys the
 * host gave it (`agentdRequests.ts`) and answers with them, so an answer to a
 * question of an earlier connection cannot settle a later one's. A dismissal
 * that carries a key is the host's own -- a paired phone answered, or the
 * Agent withdrew the question -- and is not answered; one without is answered
 * with a cancel, as before the host shared requests.
 */
export function useUserInputs(connected: boolean, respond: (id: PendingInput["rpcId"], result: unknown, keys?: RequestKeys) => Promise<void> = respondAgentdRequest) {
  const [queue, setQueue] = useState<PendingInput[]>([]);
  const [sending, setSending] = useState(false);
  const [failed, setFailed] = useState(false);
  const items = useRef(queue); const active = useRef<string | undefined>(undefined); const generation = useRef(0);
  const update = useCallback((next: PendingInput[]) => { items.current = next; setQueue(next); }, []);
  // With its keys when it has any; a host that gave none is answered as before.
  const send = useCallback((pending: PendingInput, result: unknown) => {
    const keys = requestKeys(pending);
    return keys ? respond(pending.rpcId, result, keys) : respond(pending.rpcId, result);
  }, [respond]);
  useEffect(() => { generation.current++; active.current = undefined; update([]); setSending(false); setFailed(false); return () => { generation.current++; }; }, [connected, update]);
  const enqueue = useCallback((event: AgentdRequestEvent) => {
    const request = event.params as UserInputRequest;
    const pending: PendingInput = { rpcId: event.id, request, ...requestKeys(event) };
    // What an ended connection asked is gone with it; the other service's live one stays.
    const live = onConnection(items.current, liveConnectionsOf(event));
    if (live !== items.current && active.current && !live.some((p) => p.request.inputId === active.current)) { active.current = undefined; setSending(false); }
    if (live.some((p) => p.requestId && pending.requestId ? p.requestId === pending.requestId : p.request.inputId === request.inputId)) { if (live !== items.current) update(live); return; }
    if (live.length >= 16) { if (live !== items.current) update(live); void send(pending, cancel).catch(() => undefined); return; }
    update([...live, pending]);
  }, [send, update]);
  const dismiss = useCallback((id: string, keys?: RequestKeys) => {
    const pending = items.current.find((p) => p.request.inputId === id && dismisses(keys ?? {}, p));
    if (!pending) return;
    update(items.current.filter((p) => p !== pending));
    if (active.current === id) { active.current = undefined; setSending(false); }
    setFailed(false);
    // The host settled its own; any other also releases the reverse RPC wait
    // when the vendor cancels first.
    if (!keys?.requestId) void send(pending, cancel).catch(() => undefined);
  }, [send, update]);
  const clearSession = useCallback((id: string) => { for (const p of [...items.current]) if (p.request.sessionId === id) dismiss(p.request.inputId); }, [dismiss]);
  const answer = useCallback(async (response: UserInputResponse) => {
    const pending = items.current[0]; if (!pending || active.current) return;
    const id = pending.request.inputId; const epoch = generation.current;
    active.current = id; setSending(true); setFailed(false);
    try {
      await send(pending, response);
      if (epoch === generation.current) update(items.current.filter((p) => p !== pending));
    } catch (cause) {
      if (epoch !== generation.current || !items.current.includes(pending)) return;
      // Answered elsewhere first, or withdrawn: there is nothing to retry.
      if (alreadySettled(cause)) update(items.current.filter((p) => p !== pending));
      else setFailed(true);
    }
    finally { if (epoch === generation.current && active.current === id) { active.current = undefined; setSending(false); } }
  }, [send, update]);
  return { queue, sending, failed, enqueue, dismiss, clearSession, answer };
}
