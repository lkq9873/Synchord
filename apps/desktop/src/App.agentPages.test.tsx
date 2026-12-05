// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import { rememberAgentCommands } from "./agentCommandMemory";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealthNotification } from "./generated/AgentHealthNotification";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), listen: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  respondAgentdRequest: vi.fn().mockResolvedValue(undefined),
  listenAgentd: api.listen,
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

const agent = (id: AgentDescriptor["id"], name: string): AgentDescriptor => ({ id, name, available: true, capabilities: [], models: [], reasoningEfforts: [] });

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  const state: GetDurableStateResponse = {
    schemaVersion: 1,
    settings: { preferredAgent: "claude", hiddenBuiltinAgents: [], builtinAgentOrder: ["claude", "codex", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [agent("claude", "Claude Code"), agent("codex", "Codex")] };
    if (method === "state.snapshot") return state;
    if (method === "agent.claudeSettings.read") return { keys: [{ key: "effortLevel", kind: "enum", description: "Reasoning effort", choices: ["low", "high"], scopes: ["user", "project", "local"] }], values: {}, sources: [] };
    if (method === "agent.experimentalFeatures.read") return { features: [] };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function agentPage(name: string) {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: /Settings/ }));
  await screen.findByRole("dialog", { name: "General" });
  // Agent's pages are folded while another section is open: choosing Agent opens them first.
  if (!screen.queryByRole("group", { name: "Agents" })) fireEvent.click(screen.getByRole("tab", { name: "Agents" }));
  fireEvent.click(within(screen.getByRole("group", { name: "Agents" })).getByRole("tab", { name }));
  return (kind: string) => within(document.querySelector(`.agent-page-row[data-kind="${kind}"]`) as HTMLElement).getByRole("button", { name: "Open" });
}

/**
 * Settings → Agent with no conversation open (the service's `agent.*`): a row opens the same page its command opens in a
 * conversation, read for the Agent itself in the project chosen, over the
 * settings window, and nothing starts a conversation.
 */
it("opens Claude Code's settings for the project chosen, with no conversation, over Settings", async () => {
  rememberAgentCommands("claude", [{ name: "config", description: "", aliases: ["settings"], action: { type: "manage_agent_settings" } }]);
  const open = await agentPage("Claude Code");
  fireEvent.click(open("own_settings"));
  expect(await screen.findByRole("dialog", { name: "Claude Code settings" })).toBeTruthy();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.claudeSettings.read", { workspacePath: "/projects/alpha" }));
  // Settings is still open beneath, and closing the page leads back to it.
  expect(screen.getByRole("dialog", { name: "Claude Code" })).toBeTruthy();
  fireEvent.click(within(screen.getByRole("dialog", { name: "Claude Code settings" })).getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("dialog", { name: "Claude Code settings" })).toBeNull();
  expect(screen.getByRole("dialog", { name: "Claude Code" })).toBeTruthy();
  expect(api.call.mock.calls.some(([method]) => method === "session.open" || method === "session.create" || String(method).startsWith("session.claudeSettings"))).toBe(false);
});

it("opens Codex's experimental features with none of its conversations ever open here, for the side in front", async () => {
  rememberAgentCommands("codex", [{ name: "experimental", description: "", aliases: [], action: { type: "manage_experimental_features" } }]);
  const open = await agentPage("Codex");
  fireEvent.click(open("experimental"));
  expect(await screen.findByRole("dialog", { name: "Experimental features" })).toBeTruthy();
  // One service: no side to name.
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.experimentalFeatures.read", { agent: "codex" }));
});

/**
 * A Muse Code conversation kept a newer allowance reading, and its service
 * sent Muse Code's card by itself (`agent.health`): the card shown takes it, and nothing checks again, which
 * would read the allowance once more.
 */
it("shows the newer Muse Code allowance its service sends, with no check asked for", async () => {
  let notify: (notification: { method: string; params: unknown }) => void = () => undefined;
  api.listen.mockImplementation(async (_onRequest: unknown, onNotification: typeof notify) => { notify = onNotification; return () => undefined; });
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: unknown) => method === "agent.list"
    ? { agents: [agent("claude", "Claude Code"), agent("codex", "Codex"), agent("muse", "Muse Code")] }
    : answer(method, params));
  await agentPage("Muse Code");
  const account = () => document.querySelector(".agent-page-account span")?.textContent ?? "";
  expect(account()).toBe("Not read yet");
  const sent: AgentHealthNotification = { serviceId: "service-1", health: { id: "muse", available: true, auth: "signed_in", subscription: "Contributor", quotas: [{ label: "5 hour window", usedPercent: 40 }], detail: "", actions: [] } };
  act(() => notify({ method: "agent.health", params: sent }));
  await waitFor(() => expect(account()).toContain("40% used"));
  expect(account()).toContain("Contributor");
  expect(api.call.mock.calls.some(([method]) => method === "agent.health")).toBe(false);
});
