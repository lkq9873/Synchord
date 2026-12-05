import { useEffect } from "react";
import type { AgentKind } from "./generated/AgentKind";
import type { MarkSessionReadParams } from "./generated/MarkSessionReadParams";
import { callAgentd } from "./rpc";

/** How long a conversation stays in view before it counts as seen. */
export const SEEN_AFTER_MS = 1500;

/**
 * Tells agentd the person has seen the conversation in view
 * (`session.markRead`): once it has stayed in view for `SEEN_AFTER_MS`, and
 * again after each of its turns ends -- only while the window is visible and
 * has the focus, and otherwise as soon as it is back in front. Once for each
 * look: a window brought forward again and again asks nothing more, since a
 * conversation whose Agent is not running is marked through a process of its
 * own. agentd marks a Codex conversation read in Codex's own read state,
 * which Codex Desktop shows (Codex 0.163.0); the other Agents keep none, so
 * nothing is asked for them.
 */
export function useReadMarks(sessionId: string | undefined, agent: AgentKind | undefined, lastTurnEnded: number, connected: boolean): void {
  useEffect(() => {
    if (!connected || !sessionId || agent !== "codex") return;
    let marked = false;
    let timer: number | undefined;
    const inFront = () => document.visibilityState === "visible" && document.hasFocus();
    const look = () => {
      if (marked) return;
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        if (marked || !inFront()) return;
        marked = true;
        const params: MarkSessionReadParams = { sessionId };
        void callAgentd("session.markRead", params).catch(() => undefined);
      }, SEEN_AFTER_MS);
    };
    look();
    window.addEventListener("focus", look);
    document.addEventListener("visibilitychange", look);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("focus", look);
      document.removeEventListener("visibilitychange", look);
    };
  }, [connected, sessionId, agent, lastTurnEnded]);
}
