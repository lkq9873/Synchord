import { useCallback, useEffect, useMemo, useState } from "react";

import { backgroundFailures, loadClearedTasks, loadSeenFailures, saveClearedTasks, saveSeenFailures, withSeenFailures } from "./backgroundWork";
import type { SessionTasks } from "./generated/SessionTasks";
import type { SessionTeam } from "./generated/SessionTeam";
import { shelveTasks, withoutShelfKeys, withShelfKeys, type ShelfRecord } from "./taskShelf";

export interface BackgroundShelf {
  /** The conversation's failures the user has looked at, as the mark counts them. */
  seen: ReadonlySet<string>;
  /** Its failures not looked at before the view was last opened: they stay on top while it is open. */
  raised: ReadonlySet<string>;
  /** What the user cleared from its list (`taskShelf`). */
  cleared: ReadonlySet<string>;
  clear: (keys: string[]) => void;
}

/**
 * What the user looked at and cleared in the conversation's background view,
 * kept on this computer across starts. A failure is looked at once the view
 * shows it; the view keeps it on top until it is closed and opened again, so
 * it does not drop into Completed the moment it is seen.
 */
export function useBackgroundShelf(sessionId: string | undefined, tasks: SessionTasks | undefined, team: SessionTeam | undefined, viewOpen: boolean): BackgroundShelf {
  const [seen, setSeen] = useState<Record<string, string[]>>(loadSeenFailures);
  const [seenBefore, setSeenBefore] = useState(seen);
  const [cleared, setCleared] = useState<ShelfRecord>(loadClearedTasks);
  useEffect(() => { saveSeenFailures(seen); }, [seen]);
  useEffect(() => { saveClearedTasks(cleared); }, [cleared]);
  useEffect(() => { if (!viewOpen) setSeenBefore(seen); }, [viewOpen, seen]);
  useEffect(() => {
    if (!viewOpen || !sessionId) return;
    const failures = backgroundFailures(tasks, team);
    setSeen((current) => withSeenFailures(current, sessionId, failures));
  }, [viewOpen, sessionId, tasks, team]);
  const here = useMemo(() => new Set(sessionId ? cleared[sessionId] ?? [] : []), [cleared, sessionId]);
  const before = new Set(sessionId ? seenBefore[sessionId] ?? [] : []);
  const raised = new Set(backgroundFailures(tasks, team).filter((id) => !before.has(id)));
  // One cleared that is at hand again is listed again once it finishes.
  const returned = shelveTasks(tasks, { observed: Boolean(tasks?.observing), raised, cleared: here }).returned;
  const returnedKeys = returned.length ? JSON.stringify(returned) : "";
  useEffect(() => {
    if (sessionId && returnedKeys) setCleared((current) => withoutShelfKeys(current, sessionId, JSON.parse(returnedKeys) as string[]));
  }, [sessionId, returnedKeys]);
  const clear = useCallback((keys: string[]) => {
    if (sessionId) setCleared((current) => withShelfKeys(current, sessionId, keys));
  }, [sessionId]);
  return { seen: new Set(sessionId ? seen[sessionId] ?? [] : []), raised, cleared: here, clear };
}
