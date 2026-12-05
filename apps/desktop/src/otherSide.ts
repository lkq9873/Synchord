/**
 * The side not in front, for the pages that show one side at a time (Agent updates and usage and accounts each carry a
 * WSL / Windows switch; no side is the default). Its Agents, their updates
 * and their accounts are read from its own service, so every button acts on
 * the side the page shows.
 */
import { useCallback, useEffect, useRef, useState } from "react";

import type { AgentdServices, AgentEnvironment } from "./desktopHostContract";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import type { AgentKind } from "./generated/AgentKind";
import type { CheckAgentsHealthResponse } from "./generated/CheckAgentsHealthResponse";
import type { ListAgentsResponse } from "./generated/ListAgentsResponse";
import { callAgentd } from "./rpc";
import { useAgentUpdates, type AgentUpdates } from "./useAgentUpdates";
import { useGrokUpdate, type GrokUpdateControlState } from "./useGrokUpdate";
import { updateRunning } from "./useUpdateOperation";

/**
 * Whose cards an Agent's card a service sent by itself belongs with
 * (`agent.health`): the side in front's,
 * the other side's, or none, for a service the host no longer shows.
 */
export function cardSide(services: AgentdServices | undefined, serviceId: string): "front" | "other" | undefined {
  if (!services?.dual) return "front";
  const sent = services.services.find((service) => service.serviceId === serviceId);
  return sent ? sent.primary ? "front" : "other" : undefined;
}

/** The side in front and the other one, as the host reports them. */
export function serviceSidesOf(services: AgentdServices | undefined): { front?: AgentEnvironment; other?: { side: AgentEnvironment; serviceId?: string; state: string } } {
  if (!services?.dual) return {};
  const sides = services.services.filter((service) => service.side === "wsl" || service.side === "windows");
  const front = sides.find((service) => service.primary);
  const other = sides.find((service) => !service.primary);
  return {
    front: front?.side as AgentEnvironment | undefined,
    other: other ? { side: other.side as AgentEnvironment, serviceId: other.serviceId, state: other.state } : undefined,
  };
}

/** The first dotted number a version report carries: "2.1.322 (Claude Code)", "codex-cli 0.169.0". */
function versionNumbers(report: string | undefined): number[] | undefined {
  const found = report?.match(/\d+(?:\.\d+)+/);
  return found ? found[0].split(".").map(Number) : undefined;
}

/** Whether some Agent here is behind the same Agent there, by what discovery reported. */
export function behindOther(here: readonly AgentDescriptor[], there: readonly AgentDescriptor[]): boolean {
  return here.some((agent) => {
    const mine = versionNumbers(agent.version);
    const theirs = versionNumbers(there.find((candidate) => candidate.id === agent.id)?.version);
    if (!mine || !theirs) return false;
    for (let index = 0; index < Math.max(mine.length, theirs.length); index += 1) {
      const difference = (mine[index] ?? 0) - (theirs[index] ?? 0);
      if (difference !== 0) return difference < 0;
    }
    return false;
  });
}

/** Whether a side's updates have one to install, as its last check found. */
export function updateWaiting(updates: AgentUpdates, grok: GrokUpdateControlState): boolean {
  return [...Object.values(updates), grok].some((update) => update.snapshot?.phase === "available");
}

/** Whether a side's accounts, as last read, have one signed out. */
export function signedOutSomewhere(health: readonly AgentHealth[]): boolean {
  return health.some((item) => item.auth === "signed_out");
}

const PAGE_SIDE = "synchord.desktop.agentPageSide.v1";

/** The side the pages showed last, a per-viewer convenience: absent where storage is not. */
export function lastPageSide(): AgentEnvironment | undefined {
  try {
    const saved = globalThis.localStorage?.getItem(PAGE_SIDE);
    return saved === "wsl" || saved === "windows" ? saved : undefined;
  } catch {
    return undefined;
  }
}

export function rememberPageSide(side: AgentEnvironment): void {
  try { globalThis.localStorage?.setItem(PAGE_SIDE, side); } catch { /* the pages open on the conversation's side instead */ }
}

export interface OtherSide {
  side?: AgentEnvironment;
  serviceId?: string;
  /** A call to its service, for what a page of its sends itself (a reset card). */
  rpc: typeof callAgentd;
  /** Its service answers, so its pages can be read and acted on. */
  live: boolean;
  health: AgentHealth[];
  checking: boolean;
  checkingAgents: ReadonlySet<AgentKind>;
  checkHealth: (agents: AgentKind[]) => Promise<void>;
  /** An Agent's card its service sent by itself, in place of the one shown. */
  keepHealth: (card: AgentHealth) => void;
  updates: AgentUpdates;
  grokUpdate: GrokUpdateControlState;
  /** An update of one of its components is under way. */
  updating: boolean;
}

/**
 * The other side's updates and accounts. `knownAgents`: whether its Agents
 * are read already (kept in the workbench, which starts conversations with
 * them); `onAgents` keeps what is read or refreshed there.
 */
export function useOtherSide(services: AgentdServices | undefined, connected: boolean, knownAgents: boolean,
  onAgents: (serviceId: string, agents: AgentDescriptor[]) => void, onError: (cause: unknown) => void): OtherSide {
  const { other } = serviceSidesOf(services);
  const serviceId = other?.serviceId;
  const live = connected && other?.state === "connected" && Boolean(serviceId);
  // Stable while the service is, which the update operations key their reads on.
  const rpc = useCallback(<T,>(method: string, params: unknown) => callAgentd<T>(method, params, serviceId), [serviceId]) as typeof callAgentd;
  const [health, setHealth] = useState<AgentHealth[]>([]);
  const [checking, setChecking] = useState(false);
  const [checkingAgents, setCheckingAgents] = useState<ReadonlySet<AgentKind>>(() => new Set());
  const checkingRef = useRef(false);
  const keep = useRef(onAgents);
  keep.current = onAgents;
  const report = useRef(onError);
  report.current = onError;
  const refreshed = useCallback((agents: AgentDescriptor[], read?: AgentHealth[]) => {
    if (serviceId) keep.current(serviceId, agents);
    if (read) setHealth(read);
  }, [serviceId]);
  const updates = useAgentUpdates(live, refreshed, rpc);
  const grokUpdate = useGrokUpdate(live, refreshed, rpc);

  // What was read of a service that has gone is not shown for the next.
  useEffect(() => { setHealth([]); setCheckingAgents(new Set()); setChecking(false); checkingRef.current = false; }, [serviceId, live]);

  // Its Agents, once, from its saved discovery: cheap, and both the pages and a conversation started there need them.
  useEffect(() => {
    if (!live || !serviceId || knownAgents) return;
    let current = true;
    void callAgentd<ListAgentsResponse>("agent.list", { cached: true }, serviceId)
      .then((listed) => { if (current) keep.current(serviceId, listed.agents); })
      .catch((cause: unknown) => { if (current) report.current(cause); });
    return () => { current = false; };
  }, [live, serviceId, knownAgents]);

  const checkHealth = useCallback(async (agents: AgentKind[]) => {
    if (!live || !serviceId || checkingRef.current || agents.length === 0) return;
    checkingRef.current = true;
    setChecking(true);
    setCheckingAgents(new Set(agents));
    await Promise.all(agents.map(async (agent) => {
      try {
        const response = await callAgentd<CheckAgentsHealthResponse>("agent.health", { agents: [agent] }, serviceId);
        setHealth((current) => [...current.filter((item) => !response.agents.some((read) => read.id === item.id)), ...response.agents]);
      } catch (cause) {
        report.current(cause);
      } finally {
        setCheckingAgents((current) => { const next = new Set(current); next.delete(agent); return next; });
      }
    }));
    checkingRef.current = false;
    setChecking(false);
  }, [live, serviceId]);

  const keepHealth = useCallback((card: AgentHealth) => setHealth((current) => [...current.filter((item) => item.id !== card.id), card]), []);

  const updating = Object.values(updates).some((update) => updateRunning(update.snapshot)) || updateRunning(grokUpdate.snapshot);
  return { side: other?.side, serviceId, rpc, live, health, checking, checkingAgents, checkHealth, keepHealth, updates, grokUpdate, updating };
}
