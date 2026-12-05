// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import { agentTrigger, closeStartMenu, openStartMenu, startTags, startValue } from "./startMenu.test.helpers";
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

// Muse Code listed with its one route, as the service lists it.
const muse = { id: "muse", name: "Muse Code", available: true, capabilities: [], models: [], reasoningEfforts: [],
  transports: [{ id: "msp", name: "Muse session protocol", available: true, preferred: true, description: "" }] } as unknown as AgentDescriptor;
let created = 0;

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  created = 0;
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [muse] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "muse", hiddenBuiltinAgents: [], builtinAgentOrder: ["muse", "codex", "claude", "antigravity", "grok"] as AgentKind[] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [] };
    if (method === "session.create") {
      created += 1;
      return { agent: { id: "muse", name: "Muse Code", version: "test", protocolVersion: 1 }, openedExisting: false, nativeResumed: false, interruptedTurn: false, pendingApprovalsDropped: false,
        snapshot: { sessionId: `created-${created}`, workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "msp", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [] } };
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


// Muse Code's Contributor switch, beside it in the Agent menu: fixed as the conversation starts.
it("starts a Muse Code conversation with Contributor on when chosen beside it, and the next one on Muse's own setting", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  const panel = await openStartMenu("contributor", "Contributor");
  expect(startValue("contributor")).toBe("As Muse Code's setting");
  expect(within(panel).getByRole("option", { name: "As Muse Code's setting", selected: true })).toBeTruthy();
  expect(within(panel).getByRole("option", { name: "On" }).getAttribute("title")).toBe("On\nYour content, including inter-session messages, may be used for product improvement");
  fireEvent.click(within(panel).getByRole("option", { name: "On" }));
  expect(startValue("contributor")).toBe("On");
  closeStartMenu();
  expect(agentTrigger()?.textContent).toBe("Muse Code");
  expect(startTags()).toEqual(["Contributor"]);
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "muse", startChoices: { contributor: true } })));

  // The next new conversation is not carried on with it.
  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(startTags()).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(created).toBe(2));
  const second = api.call.mock.calls.filter(([method]) => method === "session.create")[1][1] as Record<string, unknown>;
  expect(second).not.toHaveProperty("startChoices");
});
