import { createContext, useCallback, useEffect, useRef, useState } from "react";

import type { FeedbackResponse } from "./generated/FeedbackResponse";
import type { FeedbackTarget } from "./generated/FeedbackTarget";
import type { PreviewFeedbackResponse } from "./generated/PreviewFeedbackResponse";
import { callAgentd } from "./rpc";

/** The service's answer when a panel acted on drafts another changed first. */
const STALE = -32043;

function stale(cause: unknown): boolean {
  const code = (cause as { code?: unknown } | null)?.code;
  return code === STALE || /-32043|revision/i.test(cause instanceof Error ? cause.message : String(cause));
}

/**
 * A conversation's feedback drafts: comments on passages of
 * its answers and lines of its diffs, kept by the service until they are sent
 * together as one turn or removed. Every change names the revision last read;
 * a stale one reloads and says so, and never overwrites another panel's work.
 */
export function useFeedback(sessionId: string | undefined, connected: boolean) {
  const [state, setState] = useState<FeedbackResponse>();
  const [failure, setFailure] = useState<string>();
  const [staleNotice, setStaleNotice] = useState(false);
  const revision = useRef(0);
  const generation = useRef(0);

  const reload = useCallback(async () => {
    if (!sessionId) return;
    const current = ++generation.current;
    try {
      const response = await callAgentd<FeedbackResponse>("session.feedback.list", { sessionId });
      if (generation.current === current) { revision.current = response.revision; setState(response); }
    } catch (cause) {
      if (generation.current === current) setFailure(cause instanceof Error ? cause.message : String(cause));
    }
  }, [sessionId]);

  useEffect(() => {
    setState(undefined); setFailure(undefined); setStaleNotice(false);
    if (sessionId && connected) void reload();
  }, [sessionId, connected, reload]);

  const change = useCallback(async (method: string, params: Record<string, unknown>) => {
    if (!sessionId) return;
    setFailure(undefined); setStaleNotice(false);
    try {
      const response = await callAgentd<FeedbackResponse>(method, { sessionId, revision: revision.current, ...params });
      revision.current = response.revision; setState(response);
    } catch (cause) {
      if (stale(cause)) setStaleNotice(true);
      else setFailure(cause instanceof Error ? cause.message : String(cause));
      // A refused send may still advance the revision; read again either way.
      await reload();
      throw cause;
    }
  }, [sessionId, reload]);

  return {
    drafts: state?.drafts ?? [],
    lastSend: state?.lastSend,
    failure,
    stale: staleNotice,
    reload,
    add: (target: FeedbackTarget, selectedText: string, comment: string) => change("session.feedback.add", { target, selectedText, comment }),
    edit: (id: string, comment: string) => change("session.feedback.edit", { id, comment }),
    remove: (id: string) => change("session.feedback.remove", { id }),
    send: (prompt: string) => change("session.feedback.send", { prompt }),
    preview: async (prompt: string) => sessionId
      ? (await callAgentd<PreviewFeedbackResponse>("session.feedback.preview", { sessionId, revision: revision.current, prompt })).prompt : "",
  };
}

export type Feedback = ReturnType<typeof useFeedback>;

/**
 * What a drawn answer needs to take feedback: the conversation's drafts, and
 * whether its turns can be commented on now (an ended turn, a live service).
 */
export const FeedbackContext = createContext<Feedback | undefined>(undefined);
