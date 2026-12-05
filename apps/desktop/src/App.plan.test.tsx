// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  listenAgentd: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native", title: "Conversation a", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const opened: CreateSessionResponse = {
  agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions: [], turns: [], acceptsImagePrompts: true,
    pendingPlan: { planId: "plan-1", turnId: "turn-plan" as never, markdown: "1. Write PLAN_IMPLEMENTED" },
    commands: [
      { name: "memories", description: "Manage Codex memory defaults and reset saved memories", aliases: [], action: { type: "manage_memories" } },
      { name: "agents", description: "Show this conversation's subagents", aliases: ["agent", "subagents"], action: { type: "show_subagents" } },
    ] },
};

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  const state: GetDurableStateResponse = {
    schemaVersion: 1,
    settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened;
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.memories.read") return { settings: { enabled: true, useMemories: true, generateMemories: false } };
    if (method === "session.memory.read") return { memory: { status: "available", summary: "Keeps replies short." } };
    if (method === "session.plan.decide") return { snapshot: { ...opened.snapshot, pendingPlan: undefined, seq: 1 }, turnId: "turn-implement" };
    if (method === "session.subagents.list") return { subagents: [], subagentsOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    if (method === "session.focus") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });

/**
 * Codex's finished plan: above the
 * composer, its three ways on; carried out by the service in one call, which
 * changes the mode itself, never resent; gone once decided.
 */
it("carries out Codex's finished plan from above the composer, in one call", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  await waitFor(() => expect(composer().disabled).toBe(false));
  const card = await screen.findByRole("region", { name: "Carry out this plan?" });
  fireEvent.click(within(card).getByRole("button", { name: "Yes, carry it out" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.plan.decide", { sessionId: "a", planId: "plan-1", decision: "implement" }));
  await waitFor(() => expect(screen.queryByRole("region", { name: "Carry out this plan?" })).toBeNull());
  expect(api.call.mock.calls.filter(([method]) => method === "session.plan.decide")).toHaveLength(1);
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "session.setConfigOption")).toBe(false);
});
