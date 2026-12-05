import { useCallback, useRef, useState } from "react";

/**
 * A stop the user pressed while a message was still starting. Opened from its
 * record, a conversation's Agent starts with the first send, which
 * takes seconds, and `turn.start` answers only then: until it has, there is
 * no turn to stop. The send takes the stop when it can act on it -- before
 * the turn starts, the message is not sent and its words go back to the
 * composer; once the turn has an id, that turn is stopped.
 */
export function usePendingStop() {
  const requested = useRef<string | undefined>(undefined);
  const [stopping, setStopping] = useState<string>();

  /** The user pressed Stop on `sessionId`'s message that is starting. */
  const request = useCallback((sessionId: string) => {
    requested.current = sessionId;
    setStopping(sessionId);
  }, []);

  /** Whether a stop is waiting for `sessionId`'s send; taking it clears it. */
  const take = useCallback((sessionId: string) => {
    if (requested.current !== sessionId) return false;
    requested.current = undefined;
    setStopping(undefined);
    return true;
  }, []);

  return { stopping, request, take };
}
