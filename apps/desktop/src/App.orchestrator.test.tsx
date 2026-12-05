// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), listen: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  listenAgentd: api.listen,
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

// Antigravity 2.34.0's menu (its handoff of 2026-11-22): one Orchestrator, and the models it can plan and carry out with.
const antigravity: AgentDescriptor = {
  id: "antigravity", name: "Antigravity", available: true, capabilities: ["model_selection", "reasoning_effort"], reasoningEfforts: ["low", "high"],
  models: ["Orchestrator", "Gemini 4 Carbon (Medium)", "GPT-OSS 120B (Medium)"],
  modelDetails: [
    { id: "Orchestrator", name: "Orchestrator", description: "Plans with one model and carries out the plan with another" },
    { id: "Gemini 4 Carbon (Medium)", name: "Gemini 4 Carbon", aliases: ["Gemini 4 Carbon (High)", "Gemini 4 Carbon (Low)"] }, { id: "GPT-OSS 120B (Medium)", name: "GPT-OSS 120B (Medium)" },
  ],
  modelReasoningEfforts: [{ model: "Orchestrator", efforts: [] }, { model: "Gemini 4 Carbon (Medium)", efforts: ["low", "medium", "high"] }, { model: "GPT-OSS 120B (Medium)", efforts: [] }],
};

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [antigravity] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "antigravity", hiddenBuiltinAgents: [], builtinAgentOrder: ["antigravity", "codex", "claude", "grok", "muse"] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [] };
    if (method === "agent.startOptions") return { options: [] };
    if (method === "session.create") return { agent: { id: "antigravity", name: "Antigravity", version: "2.34.0", protocolVersion: 1 }, openedExisting: false, nativeResumed: false, interruptedTurn: false, pendingApprovalsDropped: false,
      snapshot: { sessionId: "created-1", workspaceRoot: "alpha", workspacePath: String(params.workspacePath), transport: "antigravity_server", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [] } };
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "settings.update" || method === "session.focus" || method === "session.update") return params;
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

const menuOf = () => screen.getByRole("group", { name: "Model and reasoning effort" });
const open = () => fireEvent.click(document.querySelector<HTMLButtonElement>(".new-conversation .composer-config-trigger")!);
const point = (name: RegExp) => fireEvent.mouseEnter(within(menuOf()).getByRole("button", { name }));

const options = (name: string) => screen.getByRole("listbox", { name });

async function chooseOrchestratorItself() {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  open();
  // Chosen, the Orchestrator keeps the menu open: its rows are set here, all four
  // without opening the menu again.
  fireEvent.click(within(menuOf()).getByRole("option", { name: "Orchestrator" }));
  await waitFor(() => expect(document.activeElement?.textContent).toMatch(/^Plan model/));
}
const start = () => {
  fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
};

it("chooses the Orchestrator's plan and execution models as the conversation starts, one with a single effort on one side only", async () => {
  await chooseOrchestratorItself();
  point(/^Plan model/);
  fireEvent.click(within(options("Plan model")).getByRole("option", { name: "Gemini 4 Carbon" }));
  expect(screen.queryByRole("listbox", { name: "Plan model" })).toBeNull();
  // Carbon has three efforts: its row; GPT-OSS one: none.
  point(/^Plan reasoning effort/);
  fireEvent.click(within(options("Plan reasoning effort")).getByRole("option", { name: /^high/ }));
  point(/^Execution model/);
  fireEvent.click(within(options("Execution model")).getByRole("option", { name: "GPT-OSS 120B (Medium)" }));
  expect(within(menuOf()).queryByRole("button", { name: /^Execution reasoning effort/ })).toBeNull();
  // It is the execution model, so it cannot be the plan's too: said in its row.
  point(/^Plan model/);
  const held = within(options("Plan model")).getByRole("option", { name: /^GPT-OSS/ }) as HTMLButtonElement;
  expect(held.disabled).toBe(true);
  expect(held.textContent).toContain("It is the execution model, and has only one effort");
  // No model of its own tiers is said to take none: its rows carry them.
  expect(screen.queryByText(/does not take a reasoning effort/)).toBeNull();
  start();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({
    agent: "antigravity", model: "Orchestrator",
    startChoices: { orchestratorPlanModel: "Gemini 4 Carbon (Medium)", orchestratorPlanEffort: "high", orchestratorExecutionModel: "GPT-OSS 120B (Medium)" },
  })));
});

it("takes one model for both, at two efforts", async () => {
  await chooseOrchestratorItself();
  point(/^Plan model/);
  fireEvent.click(within(options("Plan model")).getByRole("option", { name: "Gemini 4 Carbon" }));
  point(/^Execution model/);
  fireEvent.click(within(options("Execution model")).getByRole("option", { name: "Gemini 4 Carbon" }));
  // The plan runs at Carbon's own effort, medium, so what carries it out starts one lower.
  expect(within(menuOf()).getByRole("button", { name: /^Execution reasoning effort/ }).textContent).toMatch(/low$/i);
  point(/^Execution reasoning effort/);
  for (const name of [/^Agent default/, /^medium/i]) {
    const held = within(options("Execution reasoning effort")).getByRole("option", { name }) as HTMLButtonElement;
    expect(held.disabled).toBe(true);
    expect(held.textContent).toContain("The plan model runs at this effort");
  }
  expect((within(options("Execution reasoning effort")).getByRole("option", { name: /^high/i }) as HTMLButtonElement).disabled).toBe(false);
  point(/^Plan reasoning effort/);
  expect((within(options("Plan reasoning effort")).getByRole("option", { name: /^low/i }) as HTMLButtonElement).textContent).toContain("The execution model runs at this effort");
  fireEvent.click(within(options("Plan reasoning effort")).getByRole("option", { name: /^high/i }));
  start();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({
    agent: "antigravity", model: "Orchestrator",
    startChoices: { orchestratorPlanModel: "Gemini 4 Carbon (Medium)", orchestratorPlanEffort: "high", orchestratorExecutionModel: "Gemini 4 Carbon (Medium)", orchestratorExecutionEffort: "low" },
  })));
});
