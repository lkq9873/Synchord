import { useEffect, useState } from "react";

import type { SessionEvent } from "./generated/SessionEvent";
import { listenAgentdNotifications } from "./rpc";

/** How long a burst of file notices is gathered into one refresh. */
export const FILE_NOTICE_SETTLE_MS = 400;

/**
 * The sequence number of the last file notice an Agent sent for this
 * conversation, a burst gathered into one: Grok Build says what it wrote as
 * it writes (`files_changed`, from its `_x.ai/fs_notify`), so the Changes
 * panel follows within the turn rather than only at its end. Zero until one
 * comes; the conversation's own sequence numbers only grow, so the largest of
 * this and the last finished turn's is a refresh key.
 */
export function useFilesChangedSeq(sessionId: string | undefined): number {
  const [seq, setSeq] = useState(0);
  useEffect(() => {
    setSeq(0);
    if (!sessionId) return;
    let live = true;
    let latest = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stop: (() => void) | undefined;
    void listenAgentdNotifications((notification) => {
      if (notification.method !== "session.event") return;
      const event = (notification.params as { event?: SessionEvent } | undefined)?.event;
      if (!event || event.sessionId !== sessionId || event.event.type !== "files_changed") return;
      latest = Math.max(latest, event.seq);
      if (timer !== undefined) clearTimeout(timer);
      timer = setTimeout(() => { if (live) setSeq(latest); }, FILE_NOTICE_SETTLE_MS);
    }).then((unlisten) => { if (live) stop = unlisten; else unlisten(); }, () => undefined);
    return () => { live = false; if (timer !== undefined) clearTimeout(timer); stop?.(); };
  }, [sessionId]);
  return seq;
}
