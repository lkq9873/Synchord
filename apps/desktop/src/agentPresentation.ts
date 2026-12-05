import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { UserSettings } from "./generated/UserSettings";

const BUILTIN_ORDER: AgentKind[] = ["codex", "claude", "antigravity", "grok", "muse"];

export function presentedAgents(agents: AgentDescriptor[], settings?: UserSettings): AgentDescriptor[] {
  const hidden = new Set(settings?.hiddenBuiltinAgents ?? []);
  const rank = new Map(normalizeBuiltinOrder(settings?.builtinAgentOrder ?? []).map((agent, index) => [agent, index]));
  return agents
    .filter((agent) => !hidden.has(agent.id))
    .sort((left, right) => (rank.get(left.id) ?? 99) - (rank.get(right.id) ?? 99));
}

/** The Agents to show, in order: the saved order, then every Agent it does not name, each once. */
export function normalizeBuiltinOrder(order: AgentKind[]): AgentKind[] {
  const unique = order.filter((agent, at) => order.indexOf(agent) === at);
  return [...unique, ...BUILTIN_ORDER.filter((agent) => !unique.includes(agent))];
}

/**
 * Move one built-in Agent to a position, for drag reordering.
 *
 * Not the swap the arrow buttons used. Dragging a row three places down and
 * swapping it with whatever sits there would move that one three places up,
 * which is not what dropping something looks like -- the rows in between have
 * to shift by one, so the entry is removed and reinserted.
 *
 * Returns the order unchanged when nothing would move, so a drop on the row you
 * picked up does not write a settings document.
 */
export function reorderBuiltinAgents(
  order: AgentKind[],
  sourceId: AgentKind,
  targetIndex: number,
): AgentKind[] {
  const normalized = normalizeBuiltinOrder(order);
  const from = normalized.indexOf(sourceId);
  if (from < 0) return normalized;
  const to = Math.max(0, Math.min(normalized.length - 1, targetIndex));
  if (from === to) return normalized;
  const next = [...normalized];
  next.splice(from, 1);
  next.splice(to, 0, sourceId);
  return next;
}
