import { useEffect, useState } from "react";

import type { ContextMention } from "./generated/ContextMention";
import type { ContextMentionCandidate } from "./generated/ContextMentionCandidate";
import type { ContextMentionKind } from "./generated/ContextMentionKind";
import type { ListContextMentionsParams } from "./generated/ListContextMentionsParams";
import type { ListContextMentionsResponse } from "./generated/ListContextMentionsResponse";
import { callAgentd } from "./rpc";

/**
 * Antigravity's own `@` references (`session.mentions.*`, its language
 * server 2.34.0): a past conversation, a terminal or a rule, sent with the
 * message as a structured item rather than as words in it. The service also
 * lists MCP tools, resources and prompts; the menu offers these three.
 */
export const REFERENCE_KINDS: readonly ContextMentionKind[] = ["conversation", "terminal", "rule"];

/** One reference chosen for the next message, and how its chip names it. */
export interface ChosenReference {
  key: string;
  kind: ContextMentionKind;
  label: string;
  mention: ContextMention;
}

/** The wire mention for a candidate the service listed, or none for a kind the menu does not offer. */
export function referenceOf(candidate: ContextMentionCandidate): ChosenReference | undefined {
  const key = `${candidate.kind}:${candidate.id}`;
  const label = candidate.label;
  switch (candidate.kind) {
    case "conversation":
      return { key, kind: candidate.kind, label, mention: { kind: "conversation", id: candidate.id, title: candidate.label } };
    case "terminal":
      return { key, kind: candidate.kind, label, mention: { kind: "terminal", processId: candidate.id, name: candidate.label, ...(candidate.lastCommand ? { lastCommand: candidate.lastCommand } : {}) } };
    case "rule":
      return { key, kind: candidate.kind, label, mention: { kind: "rule", rulePath: candidate.id, ruleName: candidate.label, ...(candidate.description ? { description: candidate.description } : {}) } };
    default:
      return undefined;
  }
}

/** How long typing settles before Antigravity is asked, as the file search waits. */
const SETTLE_MS = 120;

/**
 * Antigravity's references for the mention being typed, read from the
 * conversation's language server; an older query's answer is dropped, and
 * one it cannot give (a conversation not open yet) lists none.
 */
export function useContextReferences(sessionId: string | undefined, query: string | undefined): { candidates: ContextMentionCandidate[]; loading: boolean; limits?: Pick<ListContextMentionsResponse, "conversationWarnBytes" | "conversationMaxBytes"> } {
  const [state, setState] = useState<{ candidates: ContextMentionCandidate[]; loading: boolean; limits?: Pick<ListContextMentionsResponse, "conversationWarnBytes" | "conversationMaxBytes"> }>({ candidates: [], loading: false });
  useEffect(() => {
    if (!sessionId || query === undefined) { setState({ candidates: [], loading: false }); return; }
    let live = true;
    setState((old) => ({ ...old, loading: true }));
    const timer = setTimeout(() => {
      const params: ListContextMentionsParams = { sessionId, kinds: [...REFERENCE_KINDS], query, limit: 30 };
      callAgentd<ListContextMentionsResponse>("session.mentions.list", params)
        .then((answer) => {
          if (live) setState({ candidates: answer.candidates.filter((candidate) => REFERENCE_KINDS.includes(candidate.kind)), loading: false,
            limits: { conversationWarnBytes: answer.conversationWarnBytes, conversationMaxBytes: answer.conversationMaxBytes } });
        })
        .catch(() => { if (live) setState({ candidates: [], loading: false }); });
    }, SETTLE_MS);
    return () => { live = false; clearTimeout(timer); };
  }, [sessionId, query]);
  return state;
}
