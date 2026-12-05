// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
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

// As agentd describes a missing Agent: Muse Code and Grok Build with no routes
// (Muse lists its routes only where it is found; Grok Build never has).
const agent = (id: AgentDescriptor["id"], name: string, transport: string): AgentDescriptor => ({ id, name, available: false, capabilities: [], models: [], reasoningEfforts: [], transports: id === "muse" || id === "grok" ? [] : [{ id: transport, name: transport, available: false, preferred: true, description: "" }] }) as unknown as AgentDescriptor;
/** A computer where `agents` is all that discovery found. */
function computer(agents: AgentDescriptor[]) {
  const state: GetDurableStateResponse = { schemaVersion: 1, settings: { preferredAgent: agents[0].id, hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "a", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [] };
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents };
    if (method === "state.snapshot") return state;
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "agent.health") return { agents: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
}

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
});
afterEach(cleanup);

// Codex 18: on a computer without Codex, the start page leads
// to where Synchord installs it, instead of only saying it is not there.
it("leads from a missing Codex to Agent updates, where it is installed", async () => {
  computer([agent("codex", "Codex", "native")]);
  render(<App />);
  const page = await screen.findByRole("region", { name: /New session/ });
  expect(await within(page).findByText("Codex is not installed on this computer. Agent updates can install it, the vendor's official way.")).toBeTruthy();
  fireEvent.click(within(page).getByRole("button", { name: "Install…" }));
  const updates = await screen.findByRole("dialog", { name: "Agent updates" });
  // Its row there: not installed, and the first step installs it.
  expect(within(updates).getByText("Not installed")).toBeTruthy();
  expect(within(updates).getByRole("button", { name: "Install…" })).toBeTruthy();
});

it("lets a missing Agent that Synchord can install be chosen", async () => {
  const codex = { ...agent("codex", "Codex", "native"), available: true, transports: [{ id: "native", name: "native", available: true, preferred: true, description: "" }] } as unknown as AgentDescriptor;
  computer([codex, agent("claude", "Claude Code", "native"), agent("muse", "Muse Code", "msp"), agent("grok", "Grok Build", "acp")]);
  render(<App />);
  const page = await screen.findByRole("region", { name: /New session/ });
  fireEvent.click(await within(page).findByRole("button", { name: "Codex" }));
  for (const name of [/Grok Build/, /Muse Code/]) {
    const option = await screen.findByRole("option", { name }) as HTMLButtonElement;
    expect(option.disabled).toBe(false);
    expect(option.textContent).toContain("Not installed");
  }
  const claude = screen.getByRole("option", { name: /Claude Code/ }) as HTMLButtonElement;
  expect(claude.disabled).toBe(false);
  expect(claude.textContent).toContain("Not installed");
  fireEvent.click(claude);
  expect(await within(page).findByText("Claude Code is not installed on this computer. Agent updates can install it, the vendor's official way.")).toBeTruthy();
  expect(within(page).getByRole("button", { name: "Install…" })).toBeTruthy();
});
