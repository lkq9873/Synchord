// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";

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

const codex = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] } as unknown as AgentDescriptor;
const ASK = "Do you trust this Codex project? If you trust it, Codex will load its project-local configuration, hooks, and rules when you open the conversation.";
// A refusal as the desktop host hands it over: its words, and the service's code and data beside them.
const trustRefusal = () => Object.assign(new Error(`remote RPC error -32056: ${ASK}`), {
  code: -32056, data: { workspacePath: "/projects/alpha", projectPaths: ["/projects/alpha"] },
});
let creations: Record<string, unknown>[] = [];

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  creations = [];
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] as AgentKind[] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [] };
    if (method === "session.create") {
      creations.push(params);
      // Codex's own question, until the person has answered it.
      if (!params.codexProjectTrust) throw trustRefusal();
      return { agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: false, nativeResumed: false, interruptedTurn: false, pendingApprovalsDropped: false,
        snapshot: { sessionId: `created-${creations.length}`, workspaceRoot: "alpha", workspacePath: "/projects/alpha", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [] } };
    }
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "settings.update" || method === "session.focus" || method === "session.update") return params;
    if (method === "terminal.closeWorkspace") return {};
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

// Round 11's F8: Codex trusts a folder only when the person says so, asked before its first conversation there.
it("asks whether to trust a folder's own Codex settings, and opens the conversation with the answer", async () => {
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Open without a message" }));
  const dialog = await screen.findByRole("dialog", { name: "Trust this folder's Codex settings?" });
  expect(within(dialog).getByText("/projects/alpha")).toBeTruthy();
  expect(creations).toHaveLength(1);
  // Not a failure of the start: nothing is said under the box.
  expect(screen.queryByText(ASK)).toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "Open without them" }));
  await waitFor(() => expect(creations).toHaveLength(2));
  expect(creations[1].codexProjectTrust).toEqual({ workspacePath: "/projects/alpha", projectPaths: ["/projects/alpha"], decision: "untrusted" });
  expect(screen.queryByRole("dialog", { name: "Trust this folder's Codex settings?" })).toBeNull();
});

it("leaves the conversation unopened when the question is put away", async () => {
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Open without a message" }));
  const dialog = await screen.findByRole("dialog", { name: "Trust this folder's Codex settings?" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("dialog", { name: "Trust this folder's Codex settings?" })).toBeNull();
  expect(creations).toHaveLength(1);
});
