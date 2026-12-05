import { useEffect, useState } from "react";

import type { AgentKind } from "./generated/AgentKind";
import type { SessionLaunchOptions } from "./generated/SessionLaunchOptions";
import type { SessionToolRestrictions } from "./generated/SessionToolRestrictions";
import type { UiText } from "./i18n";
import { callAgentd } from "./rpc";

/**
 * What a conversation was started with and keeps (`session.launchOptions`,
 * read from its own record): its appended system prompt and its tool
 * limits. Read once a conversation is in view, and again when another is;
 * a service that cannot say (an older one, a record it cannot read) leaves
 * nothing said rather than saying none were chosen.
 */
export function useLaunchOptions(sessionId: string | undefined, connected: boolean): SessionLaunchOptions | undefined {
  const [read, setRead] = useState<{ sessionId: string; options: SessionLaunchOptions }>();
  useEffect(() => {
    if (!sessionId || !connected) return;
    let live = true;
    callAgentd<SessionLaunchOptions>("session.launchOptions", { sessionId })
      .then((options) => { if (live) setRead({ sessionId, options }); })
      .catch(() => undefined);
    return () => { live = false; };
  }, [sessionId, connected]);
  return read && read.sessionId === sessionId ? read.options : undefined;
}

/** The appended prompt as its mark's hover says it: the words, cut short past a few hundred characters. */
export function promptPreview(prompt: string, limit = 600): string {
  const trimmed = prompt.trim();
  return trimmed.length > limit ? `${trimmed.slice(0, limit)}…` : trimmed;
}

/**
 * The permission modes a conversation's service refuses for what it was
 * started with (`session_tool_restrictions.rs`): Codex's full access with
 * its web search cached only, and Muse Code's with its sandbox's network
 * set. Keyed by the control and the mode, each with why, in the reader's
 * words.
 */
export function heldModes(agent: AgentKind, limits: SessionToolRestrictions | undefined, text: UiText["toolLimits"]): Record<string, Record<string, string>> {
  if (agent === "codex" && limits?.webSearchMode === "cached") return { permission_mode: { "agent-full-access": text.cachedHeld } };
  if (agent === "muse" && limits?.sandboxNetwork) return { permission_mode: { "full-access": text.networkHeld } };
  return {};
}
