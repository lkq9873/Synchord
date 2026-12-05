import type { AgentUpdateSnapshot } from "./generated/AgentUpdateSnapshot";
import { useUpdateOperation, updateRunning, type UpdateControlState } from "./useUpdateOperation";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import { callAgentd } from "./rpc";
import type { AgentUpdateTarget } from "./generated/AgentUpdateTarget";
export type AgentUpdateControlState = UpdateControlState<AgentUpdateSnapshot>;
export { updateRunning as componentUpdateRunning };
export function useAgentUpdate(target: AgentUpdateTarget, connected: boolean, onRefreshed: (agents: AgentDescriptor[], health?: AgentHealth[]) => void, rpc = callAgentd): AgentUpdateControlState {
  return useUpdateOperation<AgentUpdateSnapshot>(connected, "agent.update", target, onRefreshed, rpc);
}
