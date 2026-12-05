import { useCallback, useEffect, useRef, useState } from "react";

import type { CurrentSideConversationResponse } from "./generated/CurrentSideConversationResponse";
import type { DeleteSessionResponse } from "./generated/DeleteSessionResponse";
import type { ListSavedSideConversationsResponse } from "./generated/ListSavedSideConversationsResponse";
import type { SessionEvent } from "./generated/SessionEvent";
import type { SideConversation } from "./generated/SideConversation";
import type { SideConversationEventNotification } from "./generated/SideConversationEventNotification";
import type { SideConversationResponse } from "./generated/SideConversationResponse";
import type { SideConversationRetention } from "./generated/SideConversationRetention";
import { callAgentd } from "./rpc";
import { mergeSessionEvents } from "./sessionHydration";

/**
 * A side conversation as the desktop holds it -- Codex's `/side` or `/btw`, or
 * Claude Code's, Grok Build's and Muse Code's `/btw` -- open beside one
 * conversation. Whether it is kept is the service's to say (`retention`):
 * a saved one is put away when closed and listed with its conversation
 * (`session.side.list`), to be opened again or deleted; a temporary one, or
 * one from a service that does not say, is gone when it ends.
 */
export interface SideView {
  parentSessionId: string;
  sideSessionId: string;
  /** Kept with its conversation, or temporary and why; absent, temporary (an older service). */
  retention?: SideConversationRetention;
  events: SessionEvent[];
  /** The replay dropped events after the cursor, so what is shown is not all. */
  eventsOmitted: boolean;
  /** The turn awaiting its end: known from a start's answer or `turn_started`. */
  runningTurnId?: string;
  /** Why it can no longer be used: its process ended, or agentd no longer has it. */
  ended?: "exited" | "lost";
  /**
   * The replay's last sequence when a side the service holds live was taken
   * up: an exit at or before it is a past run's (a saved Codex side says it
   * exited each time it is put away), not this one's.
   */
  liveAfter?: number;
}

function lastSeq(events: readonly SessionEvent[]): number {
  return events.at(-1)?.seq ?? 0;
}

/** The turn a replay leaves running: started and not yet completed. */
function runningTurn(events: readonly SessionEvent[], known?: string): string | undefined {
  const completed = new Set(events.filter((event) => event.event.type === "turn_completed").map((event) => event.turnId));
  if (known && !completed.has(known)) return known;
  return [...events].reverse().find((event) => event.event.type === "turn_started" && event.turnId && !completed.has(event.turnId))?.turnId;
}

/**
 * The turn the service says is running. A long turn's start can be older than
 * the bounded replay, so the snapshot is the only place that still says so; the replay and later events can then only end it.
 */
function snapshotRunning(side: SideConversation): string | undefined {
  return [...(side.snapshot.turns ?? [])].reverse().find((turn) => turn.status === "running")?.turnId;
}

function withEvents(view: SideView, events: SessionEvent[], omitted = view.eventsOmitted): SideView {
  const merged = mergeSessionEvents(view.events, events);
  const exited = merged.some((event) => event.event.type === "agent_exited" && event.seq > (view.liveAfter ?? 0));
  return { ...view, events: merged, eventsOmitted: omitted, runningTurnId: exited ? undefined : runningTurn(merged, view.runningTurnId), ended: exited ? "exited" : view.ended };
}

/**
 * One side conversation per parent, keyed by the parent's id. Events arrive as
 * `session.sideEvent` and may precede the answer to the open that caused them;
 * they are held until it arrives and merged by sequence, never put into the
 * parent's transcript. Reconnecting to the same agentd reads each side again
 * from its last sequence; one agentd no longer has is marked lost, not
 * replaced.
 */
export function useSideConversations({ connected, onError }: { connected: boolean; onError: (error: unknown) => void }) {
  const [sides, setSides] = useState<Readonly<Record<string, SideView>>>({});
  const sidesRef = useRef(sides);
  sidesRef.current = sides;
  // Events for a parent whose open has not answered yet.
  const early = useRef(new Map<string, SessionEvent[]>());
  const opening = useRef(new Set<string>());
  // Sides this window put away, deleted or let go with their parent: their
  // last events (a Codex side's closing says `agent_exited`) do not take
  // them up again as a side from before a reload; opening one again does.
  const putAway = useRef(new Set<string>());

  const update = useCallback((parent: string, change: (view: SideView) => SideView | undefined) => {
    setSides((current) => {
      const view = current[parent];
      if (!view) return current;
      const next = change(view);
      const copy = { ...current };
      if (next) copy[parent] = next;
      else delete copy[parent];
      return copy;
    });
  }, []);

  const adopt = useCallback((side: SideConversation, turnId?: string) => {
    const parent = side.parentSessionId;
    putAway.current.delete(side.snapshot.sessionId);
    const held = early.current.get(parent)?.filter((event) => event.sessionId === side.snapshot.sessionId) ?? [];
    early.current.delete(parent);
    // Opened again, a saved side's replay holds the exit of its last run; the
    // service saying it runs now is what counts (a reopened Codex side said it had ended, with no composer).
    const liveAfter = side.snapshot.runtime === "exited" ? undefined : lastSeq(side.events);
    const view = withEvents({ parentSessionId: parent, sideSessionId: side.snapshot.sessionId, ...(side.retention ? { retention: side.retention } : {}), events: [], eventsOmitted: side.eventsOmitted, runningTurnId: turnId ?? snapshotRunning(side), ...(liveAfter === undefined ? {} : { liveAfter }) }, [...side.events, ...held]);
    // Written through, so a question asked right after a discovery finds it.
    sidesRef.current = { ...sidesRef.current, [parent]: view };
    setSides((current) => ({ ...current, [parent]: view }));
  }, []);

  /**
   * Takes up the conversation's open side when the service has one this
   * window does not know -- one from before a reload -- and reports whether a
   * side is open now. Only ever adds: the service also answers none while its
   * parent runs a review, so an absent answer is not a lost side (C6).
   */
  const discover = useCallback(async (parentSessionId: string): Promise<boolean> => {
    if (opening.current.has(parentSessionId)) return false;
    try {
      const { side } = await callAgentd<CurrentSideConversationResponse>("session.side.current", { sessionId: parentSessionId });
      if (!side || opening.current.has(parentSessionId)) return Boolean(sidesRef.current[parentSessionId]);
      const known = sidesRef.current[parentSessionId];
      if (known?.sideSessionId === side.snapshot.sessionId) {
        update(parentSessionId, (current) => withEvents({ ...current, runningTurnId: current.runningTurnId ?? snapshotRunning(side) }, side.events, current.eventsOmitted || side.eventsOmitted));
      } else {
        adopt(side);
      }
      return true;
    } catch {
      return Boolean(sidesRef.current[parentSessionId]);
    }
  }, [adopt, update]);

  /** Opens the parent's side, asking `prompt` in it when given. */
  const open = useCallback(async (parentSessionId: string, prompt?: string): Promise<boolean> => {
    if (sidesRef.current[parentSessionId] || opening.current.has(parentSessionId)) return false;
    opening.current.add(parentSessionId);
    early.current.set(parentSessionId, []);
    try {
      const answer = await callAgentd<SideConversationResponse>("session.side.open", prompt ? { sessionId: parentSessionId, prompt } : { sessionId: parentSessionId });
      adopt(answer.side, answer.turnId);
      return true;
    } catch (cause) {
      early.current.delete(parentSessionId);
      onError(cause);
      return false;
    } finally {
      opening.current.delete(parentSessionId);
    }
  }, [adopt, onError]);

  const ask = useCallback(async (parentSessionId: string, prompt: string): Promise<boolean> => {
    const view = sidesRef.current[parentSessionId];
    if (!view || view.ended || view.runningTurnId) return false;
    try {
      const { turnId } = await callAgentd<{ turnId: string }>("session.side.startTurn", { sessionId: parentSessionId, sideSessionId: view.sideSessionId, prompt });
      update(parentSessionId, (current) => current.sideSessionId === view.sideSessionId ? { ...current, runningTurnId: runningTurn(current.events, turnId) } : current);
      return true;
    } catch (cause) {
      onError(cause);
      return false;
    }
  }, [onError, update]);

  const stop = useCallback(async (parentSessionId: string) => {
    const view = sidesRef.current[parentSessionId];
    if (!view?.runningTurnId) return;
    try {
      await callAgentd("session.side.cancelTurn", { sessionId: parentSessionId, sideSessionId: view.sideSessionId, turnId: view.runningTurnId });
    } catch (cause) {
      onError(cause);
    }
  }, [onError]);

  /**
   * Ends the side: its pending work and approvals go with it. A saved side is
   * put away, kept with its conversation; a temporary one is gone.
   */
  const close = useCallback(async (parentSessionId: string) => {
    const view = sidesRef.current[parentSessionId];
    if (!view) return;
    putAway.current.add(view.sideSessionId);
    update(parentSessionId, () => undefined);
    if (view.ended === "lost") return;
    try {
      await callAgentd("session.side.close", { sessionId: parentSessionId, sideSessionId: view.sideSessionId });
    } catch (cause) {
      // Already gone on the service's side is what closing asked for.
      if (!view.ended) onError(cause);
    }
  }, [onError, update]);

  /**
   * Opens a saved side of the parent again, without a question: one side is
   * open beside a conversation at a time, so another must be closed first.
   */
  const reopen = useCallback(async (parentSessionId: string, sideSessionId: string): Promise<boolean> => {
    if (sidesRef.current[parentSessionId] || opening.current.has(parentSessionId)) return false;
    opening.current.add(parentSessionId);
    early.current.set(parentSessionId, []);
    try {
      const answer = await callAgentd<SideConversationResponse>("session.side.reopen", { sessionId: parentSessionId, sideSessionId });
      adopt(answer.side, answer.turnId);
      return true;
    } catch (cause) {
      early.current.delete(parentSessionId);
      onError(cause);
      return false;
    } finally {
      opening.current.delete(parentSessionId);
    }
  }, [adopt, onError]);

  /**
   * Deletes a saved side for good, the open one or one put away; the service
   * says what of an Agent's own history it left (`retained`, `warnings`).
   * Undefined when the service refused: the side is kept as it was.
   */
  const remove = useCallback(async (parentSessionId: string, sideSessionId: string): Promise<DeleteSessionResponse | undefined> => {
    try {
      const answer = await callAgentd<DeleteSessionResponse>("session.side.delete", { sessionId: parentSessionId, sideSessionId });
      putAway.current.add(sideSessionId);
      if (sidesRef.current[parentSessionId]?.sideSessionId === sideSessionId) update(parentSessionId, () => undefined);
      return answer;
    } catch (cause) {
      onError(cause);
      return undefined;
    }
  }, [onError, update]);

  /** The parent's saved sides, open or put away, and what could not be read of them. */
  const list = useCallback((parentSessionId: string) =>
    callAgentd<ListSavedSideConversationsResponse>("session.side.list", { sessionId: parentSessionId }), []);

  const apply = useCallback((notification: SideConversationEventNotification) => {
    const parent = notification.parentSessionId;
    const view = sidesRef.current[parent];
    if (!view) {
      const held = early.current.get(parent);
      if (held) {
        held.push(notification.event);
        return;
      }
      if (putAway.current.has(notification.event.sessionId)) return;
      // A side this window did not open -- one from before it was reloaded --
      // is taken up from its replay when it next speaks, not ignored: the
      // service keeps it, and would refuse another until it is closed.
      early.current.set(parent, [notification.event]);
      void callAgentd<{ side: SideConversation }>("session.side.read", { sessionId: parent, sideSessionId: notification.event.sessionId, afterSeq: 0 })
        .then(({ side }) => adopt(side))
        .catch(() => early.current.delete(parent));
      return;
    }
    if (notification.event.sessionId !== view.sideSessionId || notification.event.seq <= lastSeq(view.events) && view.events.some((event) => event.seq === notification.event.seq)) return;
    update(parent, (current) => current.sideSessionId === notification.event.sessionId ? withEvents(current, [notification.event]) : current);
  }, [adopt, update]);

  /** Drops a side the service closed with its parent, asking nothing. */
  const forget = useCallback((parentSessionId: string) => {
    early.current.delete(parentSessionId);
    const view = sidesRef.current[parentSessionId];
    if (view) putAway.current.add(view.sideSessionId);
    update(parentSessionId, () => undefined);
  }, [update]);

  /** The side a session id names, when it is one: approvals carry the side's id. */
  const parentOf = useCallback((sessionId: string): string | undefined =>
    Object.values(sidesRef.current).find((view) => view.sideSessionId === sessionId)?.parentSessionId, []);

  /** The parent's side as last known, including one just taken up. */
  const viewOf = useCallback((parentSessionId: string): SideView | undefined => sidesRef.current[parentSessionId], []);

  // Back on the same agentd, each side reads what it missed; a temporary side
  // agentd no longer has is lost with the restart and cannot be recovered. A
  // saved one still open there goes on; one the restart put away is listed
  // with its conversation, to be opened again, and leaves the panel (its
  // record still reads, but asks nothing until it is reopened).
  const wasConnected = useRef(connected);
  useEffect(() => {
    const reconnected = connected && !wasConnected.current;
    wasConnected.current = connected;
    if (!reconnected) return;
    for (const view of Object.values(sidesRef.current)) {
      if (view.ended) continue;
      if (view.retention?.type === "saved") {
        void callAgentd<CurrentSideConversationResponse>("session.side.current", { sessionId: view.parentSessionId })
          .then(({ side }) => side?.snapshot.sessionId === view.sideSessionId
            ? update(view.parentSessionId, (current) => withEvents(current, side.events.filter((event) => event.seq > lastSeq(current.events)), current.eventsOmitted || side.eventsOmitted))
            : update(view.parentSessionId, (current) => current.sideSessionId === view.sideSessionId ? undefined : current))
          .catch(() => update(view.parentSessionId, (current) => current.sideSessionId === view.sideSessionId ? undefined : current));
        continue;
      }
      void callAgentd<{ side: SideConversation }>("session.side.read", { sessionId: view.parentSessionId, sideSessionId: view.sideSessionId, afterSeq: lastSeq(view.events) })
        .then(({ side }) => update(view.parentSessionId, (current) => withEvents(current, side.events, current.eventsOmitted || side.eventsOmitted)))
        .catch(() => update(view.parentSessionId, (current) => ({ ...current, runningTurnId: undefined, ended: "lost" })));
    }
  }, [connected, update]);

  return { sides, open, reopen, ask, stop, close, remove, list, forget, apply, discover, parentOf, viewOf };
}

export type SideConversations = ReturnType<typeof useSideConversations>;
