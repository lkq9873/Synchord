import { useCallback, useEffect, useState } from "react";

import type { GetGitStatusResponse } from "./generated/GetGitStatusResponse";
import { callAgentd } from "./rpc";

/** How often the count is read while nothing else reads it. */
const INTERVAL_MS = 15_000;

/**
 * How many files differ from HEAD in a conversation's workspace, for the
 * Changes tab and, while the tools panel is closed, the header.
 *
 * Read when the conversation opens, after each finished turn (`refreshKey`)
 * and every 15 s while the window is shown, since files also change outside
 * any turn. The Changes view reads the same status every 2.5 s while it is
 * open and reports each read through `report`, so the two never disagree for
 * long. Undefined outside a repository and until the first read: an unread
 * count is not zero changes.
 */
export function useWorkspaceChangeCount(sessionId: string | undefined, refreshKey: number, connected: boolean) {
  const [counts, setCounts] = useState<Readonly<Record<string, number | undefined>>>({});
  const report = useCallback((id: string, status: GetGitStatusResponse) => {
    // A project of several repositories counts the changes of all of them.
    const count = !status.repository ? undefined
      : status.repositories ? status.repositories.reduce((sum, each) => sum + each.changes.length, 0)
      : status.changes.length;
    setCounts((current) => current[id] === count && id in current ? current : { ...current, [id]: count });
  }, []);
  useEffect(() => {
    if (!sessionId || !connected) return;
    let disposed = false;
    const read = async () => {
      if (globalThis.document?.visibilityState === "hidden") return;
      try {
        const status = await callAgentd<GetGitStatusResponse>("git.status", { sessionId });
        if (!disposed) report(sessionId, status);
      } catch {
        // A failed read keeps the last count rather than claiming none.
      }
    };
    void read();
    const timer = globalThis.setInterval(() => void read(), INTERVAL_MS);
    return () => {
      disposed = true;
      globalThis.clearInterval(timer);
    };
  }, [connected, refreshKey, report, sessionId]);
  return { count: sessionId ? counts[sessionId] : undefined, report };
}
