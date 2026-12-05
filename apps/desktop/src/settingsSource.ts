import { useMemo } from "react";

import type { AgentKind } from "./generated/AgentKind";
import { callAgentd } from "./rpc";

/**
 * An Agent's own settings as its page in Settings → Agent reads them: for
 * the Agent itself, with none of its conversations open (`agent.*`), in the
 * project chosen on the page. The folder goes to the side it is written for;
 * `serviceId` names the side a method without a folder goes to, the chosen
 * project's, where it is not the one in front (each side has its own
 * Agents).
 */
export interface AgentPageTarget { agent: AgentKind; workspacePath?: string; serviceId?: string }

/**
 * Where a settings dialog was opened: in a conversation, by its slash
 * command, which reads that conversation's Agent (`session.*`); or from the
 * Agent's page.
 */
export type SettingsSourceProps = { sessionId: string; page?: undefined } | { sessionId?: undefined; page: AgentPageTarget };

export type SettingsSource = { sessionId: string } | AgentPageTarget;

/**
 * A method a settings dialog calls, by both its names: a conversation's
 * `session.*` one, and the `agent.*` twin that answers alike for the
 * Agent alone.
 */
export interface SettingsMethod {
  session: string;
  agent: string;
  /** The twin serves several Agents and is told which. */
  withAgent?: boolean;
  /** The twin reads the page's folder: one it needs is offered only with a project chosen (agentPageRows). */
  withFolder?: boolean;
}

export function inConversation(source: SettingsSource): source is { sessionId: string } {
  return "sessionId" in source;
}

/**
 * The dialog's source, kept while it names the same place: its opener
 * renders often, and a dialog reads again only when what it reads changes.
 */
export function useSettingsSource(props: SettingsSourceProps): SettingsSource {
  const source: SettingsSource = props.sessionId !== undefined ? { sessionId: props.sessionId } : { ...props.page };
  const key = inConversation(source) ? `session:${source.sessionId}` : `agent:${source.agent}:${source.serviceId ?? ""}:${source.workspacePath ?? ""}`;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(() => source, [key]);
}

/**
 * One call of a settings dialog, where it was opened: the conversation's
 * method with its id, or the twin with the Agent and the folder where it
 * takes them, sent by the folder's writing to that side's service, and
 * without a folder to the chosen project's service by name.
 */
export function callSettings<T>(source: SettingsSource, method: SettingsMethod, params: Record<string, unknown> = {}): Promise<T> {
  if (inConversation(source)) return callAgentd<T>(method.session, { sessionId: source.sessionId, ...params });
  const folder = method.withFolder ? source.workspacePath : undefined;
  const sent = { ...(method.withAgent ? { agent: source.agent } : {}), ...(folder ? { workspacePath: folder } : {}), ...params };
  const service = folder ? undefined : source.serviceId;
  return service ? callAgentd<T>(method.agent, sent, service) : callAgentd<T>(method.agent, sent);
}
