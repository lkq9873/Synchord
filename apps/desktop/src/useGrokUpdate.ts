import type { GrokUpdateSnapshot } from "./generated/GrokUpdateSnapshot";
import { useUpdateOperation, updateRunning, type UpdateControlState } from "./useUpdateOperation";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import { callAgentd } from "./rpc";
export type GrokUpdateControlState = UpdateControlState<GrokUpdateSnapshot>;
export { updateRunning };
export function useGrokUpdate(connected: boolean, onRefreshed: (agents: AgentDescriptor[], health?: AgentHealth[]) => void, rpc = callAgentd): GrokUpdateControlState {
  return useUpdateOperation<GrokUpdateSnapshot>(connected, "grok.update", undefined, onRefreshed, rpc);
}
