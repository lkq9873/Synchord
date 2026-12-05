import { useCallback, useEffect, useRef, useState } from "react";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import type { CheckAgentsHealthResponse } from "./generated/CheckAgentsHealthResponse";
import type { AgentUpdatePhase } from "./generated/AgentUpdatePhase";
import type { AgentUpdateTarget } from "./generated/AgentUpdateTarget";
export interface UpdateSnapshot { phase: AgentUpdatePhase; checkId?: string; installationAttempted: boolean; }
import type { ListAgentsResponse } from "./generated/ListAgentsResponse";
import { callAgentd } from "./rpc";

export function updateRunning(snapshot?: UpdateSnapshot): boolean {
  return snapshot?.phase === "checking" || snapshot?.phase === "installing" || snapshot?.phase === "verifying";
}

export interface UpdateControlState<S extends UpdateSnapshot> {
  snapshot?: S;
  connected: boolean;
  pending: boolean;
  unavailable: boolean;
  refreshFailed: boolean;
  check: () => void;
  apply: () => void;
  status: () => void;
  /** To the version kept from before an update, where the service keeps one (`agent.update.rollback`). */
  rollback?: () => void;
}

/** Kept in App so closing Settings does not drop a job or its result refresh. */
export function useUpdateOperation<S extends UpdateSnapshot>(
  connected: boolean,
  prefix: "grok.update" | "agent.update",
  target: AgentUpdateTarget | undefined,
  onRefreshed: (agents: AgentDescriptor[], health?: AgentHealth[]) => void,
  rpc = callAgentd,
): UpdateControlState<S> {
  const [snapshot, setSnapshot] = useState<S>();
  const [pending, setPending] = useState(false);
  const [unavailable, setUnavailable] = useState(false);
  const [refreshFailed, setRefreshFailed] = useState(false);
  const generation = useRef(0);
  const inFlight = useRef(false);
  const refreshed = useRef<string | undefined>(undefined);
  const notify = useRef(onRefreshed);
  notify.current = onRefreshed;

  const request = useCallback(async (method: string, params: unknown = {}) => {
    if (!connected || inFlight.current) return;
    const epoch = generation.current;
    inFlight.current = true;
    setPending(true);
    try {
      const result = await rpc<S>(method, target ? { ...(params as object), target } : params);
      if (generation.current !== epoch) return;
      setSnapshot(result);
      setUnavailable(false);
      if (result.installationAttempted && !updateRunning(result) && result.checkId !== refreshed.current) {
        refreshed.current = result.checkId;
        const [agents, health] = await Promise.allSettled([
          rpc<ListAgentsResponse>("agent.list", {}),
          rpc<CheckAgentsHealthResponse>("agent.health", {}),
        ]);
        if (generation.current !== epoch) return;
        setRefreshFailed(agents.status === "rejected" || health.status === "rejected");
        if (agents.status === "fulfilled") notify.current(agents.value.agents, health.status === "fulfilled" ? health.value.agents : undefined);
      }
    } catch {
      if (generation.current === epoch) setUnavailable(true);
    } finally {
      if (generation.current === epoch) { inFlight.current = false; setPending(false); }
    }
  }, [connected, prefix, target, rpc]);

  useEffect(() => {
    generation.current += 1;
    inFlight.current = false;
    refreshed.current = undefined;
    setSnapshot(undefined);
    setPending(false);
    setUnavailable(false);
    setRefreshFailed(false);
    if (connected) void request(`${prefix}.status`);
    return () => { generation.current += 1; };
  }, [connected, prefix, request]);

  useEffect(() => {
    if (!connected || pending || unavailable || !updateRunning(snapshot)) return;
    const timer = globalThis.setTimeout(() => { void request(`${prefix}.status`); }, 1000);
    return () => globalThis.clearTimeout(timer);
  }, [connected, pending, unavailable, snapshot, prefix, request]);

  return {
    snapshot, connected, pending, unavailable, refreshFailed,
    check: () => { setRefreshFailed(false); void request(`${prefix}.check`); },
    apply: () => {
      if (!snapshot?.checkId || snapshot.phase !== "available" || unavailable) return;
      void request(`${prefix}.apply`, { checkId: snapshot.checkId });
    },
    status: () => { refreshed.current = undefined; void request(`${prefix}.status`); },
    ...(prefix === "agent.update" ? { rollback: () => { setRefreshFailed(false); void request(`${prefix}.rollback`); } } : {}),
  };
}
