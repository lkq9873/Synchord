import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import type { AgentUpdateTarget } from "./generated/AgentUpdateTarget";
import { callAgentd } from "./rpc";
import { useAgentUpdate, type AgentUpdateControlState } from "./useAgentUpdate";
export type AgentUpdates = Record<AgentUpdateTarget, AgentUpdateControlState>;
/** `rpc`: the side's service, for the side not in front (stable while that service is). */
export function useAgentUpdates(connected: boolean, refreshed: (agents: AgentDescriptor[], health?: AgentHealth[]) => void, rpc = callAgentd): AgentUpdates {
  return {
    codex_cli: useAgentUpdate("codex_cli", connected, refreshed, rpc),
    claude_cli: useAgentUpdate("claude_cli", connected, refreshed, rpc),
    antigravity_server: useAgentUpdate("antigravity_server", connected, refreshed, rpc),
    muse_cli: useAgentUpdate("muse_cli", connected, refreshed, rpc),
  };
}
