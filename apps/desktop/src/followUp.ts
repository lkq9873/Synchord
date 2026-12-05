import { useEffect, useState } from "react";

import type { ComposerSubmit } from "./promptQueue";

/**
 * What a message sent while the Agent works does by default: wait in
 * the queue for the turn to end, or go into the running turn at once. Queue
 * is the default, as in Claude's desktop: steering into a turn that is
 * thinking makes Claude Code drop that thinking and begin again (measured:
 * three follow-ups into one turn each cost nine minutes of it). A queued message keeps its own "Send now".
 *
 * A preference of this desktop's, kept apart from the versioned settings
 * document so that adding it reads no one's settings afresh.
 */
export type FollowUp = "queue" | "steer";

export const FOLLOW_UP_KEY = "synchord.desktop.followUp.v1";
const KEY = FOLLOW_UP_KEY;
const listeners = new Set<(value: FollowUp) => void>();

function storage(): Pick<Storage, "getItem" | "setItem"> | undefined {
  try { return globalThis.localStorage; } catch { return undefined; }
}

export function readFollowUp(store = storage()): FollowUp {
  try { return store?.getItem(KEY) === "steer" ? "steer" : "queue"; } catch { return "queue"; }
}

export function writeFollowUp(value: FollowUp, store = storage()) {
  try { store?.setItem(KEY, value); } catch { /* kept for this window only */ }
  for (const listener of listeners) listener(value);
}

/** The preference, the same in every place of the window that reads it. */
export function useFollowUp(): [FollowUp, (value: FollowUp) => void] {
  const [value, setValue] = useState(readFollowUp);
  useEffect(() => {
    listeners.add(setValue);
    return () => { listeners.delete(setValue); };
  }, []);
  return [value, writeFollowUp];
}

/** What Enter does while a turn runs: steering only where it was chosen as the default. */
export function followUpSubmit(preferred: ComposerSubmit, followUp: FollowUp): ComposerSubmit {
  return preferred === "steer" && followUp === "queue" ? "queue" : preferred;
}
