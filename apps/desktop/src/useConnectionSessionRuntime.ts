import { useCallback, useRef, useState } from "react";

import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { SessionEvent } from "./generated/SessionEvent";
import type { StartTurnResponse } from "./generated/StartTurnResponse";
import type { ConversationTurn } from "./sessionHydration";

export type ConnectionState = "disconnected" | "connecting" | "connected";
export type LiveSessionActivity = "ready" | "running" | "waiting_approval" | "exited";

export function useConnectionSessionRuntime() {
  const [connection, setConnection] = useState<ConnectionState>("disconnected");
  const [session, setSession] = useState<CreateSessionResponse>();
  const activeSessionIdRef = useRef<string | undefined>(undefined);
  const hydratingSessionEventsRef = useRef<{ sessionId: string; events: SessionEvent[] } | undefined>(undefined);
  const [liveSessionIds, setLiveSessionIds] = useState<Set<string>>(() => new Set());
  const [liveSessionActivity, setLiveSessionActivity] = useState<Record<string, LiveSessionActivity>>({});
  const [turn, setTurn] = useState<StartTurnResponse>();
  const [conversationTurns, setConversationTurns] = useState<ConversationTurn[]>([]);
  const [events, setEvents] = useState<SessionEvent[]>([]);
  const [recoveryNotice, setRecoveryNotice] = useState<string>();
  const [configChanging, setConfigChanging] = useState<string>();

  const resetActive = useCallback(() => {
    activeSessionIdRef.current = undefined;
    hydratingSessionEventsRef.current = undefined;
    setSession(undefined);
    setTurn(undefined);
    setEvents([]);
    setConversationTurns([]);
    setRecoveryNotice(undefined);
    setConfigChanging(undefined);
  }, []);

  const resetConnection = useCallback(() => {
    setConnection("disconnected");
    resetActive();
    setLiveSessionIds(new Set());
    setLiveSessionActivity({});
  }, [resetActive]);

  return {
    connection,
    setConnection,
    session,
    setSession,
    activeSessionIdRef,
    hydratingSessionEventsRef,
    liveSessionIds,
    setLiveSessionIds,
    liveSessionActivity,
    setLiveSessionActivity,
    turn,
    setTurn,
    conversationTurns,
    setConversationTurns,
    events,
    setEvents,
    recoveryNotice,
    setRecoveryNotice,
    configChanging,
    setConfigChanging,
    resetActive,
    resetConnection,
  };
}
