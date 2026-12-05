// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import { agentRow, agentTrigger, closeStartMenu, openStartMenu, startRowIds, startTags } from "./startMenu.test.helpers";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { SessionConfigOption } from "./generated/SessionConfigOption";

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

const descriptors: Record<"antigravity" | "grok", AgentDescriptor> = {
  antigravity: { id: "antigravity", name: "Antigravity", available: true, capabilities: [], models: [], reasoningEfforts: [] },
  grok: { id: "grok", name: "Grok Build", available: true, capabilities: [], models: [], reasoningEfforts: [] },
};
/** What `agent.startOptions` reads in the folder. */
const catalogs: Record<"antigravity" | "grok", SessionConfigOption[]> = {
  antigravity: [{ id: "agent_variant", name: "Agent", description: "Choose the agent for a new conversation.", category: "behavior", currentValue: "", changeBehavior: "new_session",
    choices: [{ value: "", name: "Default", description: "Use Antigravity's default agent." }, { value: "reviewer", name: "reviewer" }] }],
  grok: [{ id: "agent_profile", name: "Agent", description: "Choose the agent for a new conversation.", category: "behavior", currentValue: "", changeBehavior: "new_session",
    choices: [{ value: "", name: "Default", description: "Use Grok Build's configured agent." }, { value: "explore", name: "explore" }] }],
};
let agent: "antigravity" | "grok" = "antigravity";
let offered: SessionConfigOption[] = [];

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [descriptors[agent]] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: agent, hiddenBuiltinAgents: [], builtinAgentOrder: [agent, "codex", "claude", agent === "grok" ? "antigravity" : "grok", "muse"] as AgentKind[] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [] };
    if (method === "agent.startOptions") return { options: offered };
    if (method === "session.create") {
      const choices = params.startChoices as { agentVariant?: string; agentProfile?: string } | undefined;
      const configOptions = offered.map((option) => ({ ...option, currentValue: choices?.agentVariant ?? choices?.agentProfile ?? "" }));
      return { agent: { id: agent, name: descriptors[agent].name, version: "test", protocolVersion: 1 }, openedExisting: false, nativeResumed: false, interruptedTurn: false, pendingApprovalsDropped: false,
        snapshot: { sessionId: "created-1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions, commands: [], turns: [] } };
    }
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "settings.update" || method === "session.focus" || method === "session.update") return params;
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);


// Antigravity's custom agents and Grok Build's agent profiles, beside each in the Agent menu as Claude Code's are.
for (const [kind, name, field, pick] of [["antigravity", "Antigravity", "agentVariant", "reviewer"], ["grok", "Grok Build", "agentProfile", "explore"]] as const) {
  it(`chooses ${name}'s agent beside it in the Agent menu and starts the conversation on it`, async () => {
    agent = kind;
    offered = catalogs[kind];
    render(<App />);
    await screen.findByRole("button", { name: "Open without a message" });
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.startOptions", expect.objectContaining({ agent: kind, workspacePath: "/projects/alpha" })));
    // An Agent that lists no route to choose is asked with none, as it is
    // created (asked as `native`, Grok Build's were refused).
    expect(api.call.mock.calls.find(([method]) => method === "agent.startOptions")![1]).not.toHaveProperty("transport");
    const panel = await openStartMenu(kind === "grok" ? "agent_profile" : "agent_variant", `${name}'s agent`);
    // Its agent first, then its other start choices.
    expect(startRowIds()).toEqual(kind === "grok" ? ["agent_profile", "web_search", "plugin_dir", "tool_limits"] : ["agent_variant", "append_prompt"]);
    expect(within(panel).getByRole("option", { name: "Default agent", selected: true }).getAttribute("title"))
      .toBe(`Default agent\n${kind === "grok" ? "Use Grok Build's configured agent." : "Use Antigravity's default agent."}`);
    fireEvent.click(within(panel).getByRole("option", { name: new RegExp(`^${pick}`) }));
    closeStartMenu();
    expect(agentTrigger()?.textContent).toBe(name);
    expect(startTags()).toEqual([pick]);
    fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: kind, startChoices: { [field]: pick } })));
    // Said beside the conversation's title, not offered among its modes.
    await waitFor(() => expect(document.querySelector(".workbench-header .header-agent")?.textContent).toBe(`${pick} agent`));
    expect(screen.queryByRole("button", { name: new RegExp(`^${pick}`) })).toBeNull();
  });
}

/**
 * Where its folder has no agents of its own, Antigravity's appended prompt
 * is beside it all the same, with no agent row: not while its
 * agents are read either, so the row does not move once they are.
 */
it("puts Antigravity's appended prompt beside it where its folder has no agents of its own, and no agent row", async () => {
  agent = "antigravity";
  offered = [];
  // Its agents read only once the test lets them be.
  let release: () => void = () => undefined;
  const read = new Promise<void>((resolve) => { release = () => resolve(); });
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.startOptions") { await read; return { options: offered }; }
    return original(method, params);
  });
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.startOptions", expect.objectContaining({ agent: "antigravity" })));
  fireEvent.click(agentTrigger()!);
  expect(agentRow("antigravity")?.querySelector(".agent-picker-beside-hint")).not.toBeNull();
  await waitFor(() => expect(startRowIds()).toEqual(["append_prompt"]));
  expect(screen.queryByText("Reading…")).toBeNull();
  release();
  await act(async () => { await read; });
  expect(startRowIds()).toEqual(["append_prompt"]);
  closeStartMenu();
  // Nothing changed: nothing under the box, and nothing sent for them.
  expect(startTags()).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.anything()));
  const created = api.call.mock.calls.find(([method]) => method === "session.create")?.[1];
  for (const field of ["startChoices", "appendSystemPrompt", "toolRestrictions"]) expect(created).not.toHaveProperty(field);
});
