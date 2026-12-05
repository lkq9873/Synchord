import { useCallback, useEffect, useState } from "react";

import type { SessionMoveOperation } from "./generated/SessionMoveOperation";
import { callAgentd, listenAgentdNotifications } from "./rpc";

/**
 * The moves the service keeps, read when the service is reached and
 * followed by `session.move.changed`: a move that did not finish keeps its
 * conversation from starting its Agent until it is finished, so the
 * conversation shows it where its composer was. After the service or the
 * connection was lost, this list -- not the move asked again -- is where a
 * move stands.
 */
export function useSessionMoves(connected: boolean) {
  const [operations, setOperations] = useState<SessionMoveOperation[]>([]);

  const apply = useCallback((operation: SessionMoveOperation) => {
    setOperations((current) => [...current.filter((each) => each.operationId !== operation.operationId), operation]);
  }, []);

  useEffect(() => {
    if (!connected) { setOperations([]); return; }
    let current = true;
    let unlisten: (() => void) | undefined;
    void (async () => {
      const stop = await listenAgentdNotifications((event) => {
        if (current && event.method === "session.move.changed") apply(event.params as SessionMoveOperation);
      }).catch(() => undefined);
      if (!current) { stop?.(); return; }
      unlisten = stop;
      const answer = await callAgentd<SessionMoveOperation[]>("session.move.list", {}).catch(() => []);
      const listed = Array.isArray(answer) ? answer : [];
      // A notification that came while the list was read is newer than it.
      if (current) setOperations((seen) => [...listed.filter((each) => !seen.some((newer) => newer.operationId === each.operationId)), ...seen]);
    })().catch(() => undefined);
    return () => { current = false; unlisten?.(); };
  }, [apply, connected]);

  /** The move of this conversation that has to be finished before it goes on. */
  const unfinished = useCallback((sessionId: string | undefined) => sessionId === undefined ? undefined
    : operations.find((operation) => operation.sessionId === sessionId && operation.requiresRecovery), [operations]);

  return { apply, unfinished };
}
