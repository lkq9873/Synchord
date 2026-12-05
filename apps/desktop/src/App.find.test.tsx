// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { SessionEvent } from "./generated/SessionEvent";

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

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native",
  title: "Parser work", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const events: SessionEvent[] = [
  { sessionId: "s1", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "Look at the parser", attachments: [] } },
  { sessionId: "s1", seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "The parser splits on spaces." } },
  { sessionId: "s1", seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
];

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [saved] };
    if (method === "session.open") return { agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
      snapshot: { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 3, configOptions: [], commands: [], turns: [{ turnId: "t1", status: "completed" }] } };
    if (method === "session.events") return { events, hasMore: false, snapshotSeq: 3, compactedPrefixOmitted: false };
    if (method === "session.searchOccurrences") return { occurrences: [
      { id: "o1", turnId: "t1", speaker: "you", seq: 1, snippet: "Look at the parser", offset: 12, length: 6, ranges: [{ seq: 1, offset: 12, length: 6 }] },
      { id: "o2", turnId: "t1", speaker: "agent", seq: 2, snippet: "The parser splits on spaces.", offset: 4, length: 6, ranges: [{ seq: 2, offset: 4, length: 6 }] },
    ], revision: "r", searchedThroughSeq: 3, compactedPrefixOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

it("opens find on Ctrl+F in a conversation and finds in its record", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  // Not on the start page: there is no conversation to find in.
  fireEvent.keyDown(document.body, { key: "f", ctrlKey: true });
  expect(screen.queryByRole("search", { name: "Find in this conversation" })).toBeNull();

  fireEvent.click(screen.getAllByRole("button", { name: /Parser work/ })[0]);
  await screen.findByText("The parser splits on spaces.");
  fireEvent.keyDown(document.body, { key: "f", ctrlKey: true });
  const field = await screen.findByRole("textbox", { name: "Find in this conversation" });
  await waitFor(() => expect(document.activeElement).toBe(field));
  fireEvent.change(field, { target: { value: "parser" } });
  expect(await screen.findByText("1 / 2")).toBeTruthy();
  expect(api.call).toHaveBeenCalledWith("session.searchOccurrences", { sessionId: "s1", query: "parser", limit: 50 });
  await act(async () => { fireEvent.keyDown(field, { key: "Escape" }); });
  expect(screen.queryByRole("search", { name: "Find in this conversation" })).toBeNull();
});
