import { useEffect, useState } from "react";

import type { FileSuggestion } from "./generated/FileSuggestion";
import type { SuggestWorkspaceFilesResponse } from "./generated/SuggestWorkspaceFilesResponse";
import { callAgentd } from "./rpc";

/**
 * An `@` mention being typed at the caret, as in the Agents' own composers:
 * from an `@` at the start or after a space up to the caret, with no space
 * in it. Choosing a file puts its workspace path there, `@src/main.rs`; the
 * Agent reads the path (Claude Code also reads the file in).
 */
export interface MentionQuery {
  /** Where the `@` is. */
  start: number;
  /** What follows it, up to the caret. */
  query: string;
}

export function mentionAt(text: string, caret: number): MentionQuery | undefined {
  const before = text.slice(0, caret);
  const match = /(?:^|\s)@([^\s@"]*)$/.exec(before);
  if (!match) return undefined;
  return { start: caret - match[1].length - 1, query: match[1] };
}

/** The text with the mention replaced by the path, and where the caret goes. */
export function insertMention(text: string, mention: MentionQuery, suggestion: FileSuggestion): { text: string; caret: number } {
  const path = suggestion.directory ? `${suggestion.path}/` : suggestion.path;
  const written = /\s/.test(path) ? `@"${path}"` : `@${path}`;
  const after = text.slice(mention.start + 1 + mention.query.length);
  const inserted = written + (after.startsWith(" ") ? "" : " ");
  return { text: text.slice(0, mention.start) + inserted + after, caret: mention.start + inserted.length + (after.startsWith(" ") ? 1 : 0) };
}

/** How long typing settles before the workspace is searched. */
const SETTLE_MS = 120;

/**
 * The workspace's files and folders for the mention being typed, best match
 * first; the answer to an older query is dropped.
 */
export function useFileSuggestions(sessionId: string | undefined, query: string | undefined): { suggestions: FileSuggestion[]; loading: boolean } {
  const [state, setState] = useState<{ query?: string; suggestions: FileSuggestion[]; loading: boolean }>({ suggestions: [], loading: false });
  useEffect(() => {
    if (!sessionId || query === undefined) { setState({ suggestions: [], loading: false }); return; }
    let live = true;
    setState((old) => ({ ...old, loading: true }));
    const timer = setTimeout(() => {
      callAgentd<SuggestWorkspaceFilesResponse>("workspace.suggestFiles", { sessionId, query })
        .then((answer) => { if (live) setState({ query, suggestions: answer.suggestions, loading: false }); })
        .catch(() => { if (live) setState({ query, suggestions: [], loading: false }); });
    }, SETTLE_MS);
    return () => { live = false; clearTimeout(timer); };
  }, [sessionId, query]);
  return { suggestions: state.suggestions, loading: state.loading };
}
