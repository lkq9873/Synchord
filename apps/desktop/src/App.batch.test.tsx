// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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

const codex: AgentDescriptor = { id: "claude", name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "claude", agentVersion: "2.1.329", transport: "native",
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
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "claude", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [saved] };
    if (method === "turn.start") return { turnId: "t2" };
    if (method === "session.open") return { agent: { id: "claude", name: "Claude Code", version: "2.1.329", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
      snapshot: { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 3, configOptions: [], turns: [{ turnId: "t1", status: "completed" }],
        commands: [{ name: "batch", description: "Research and plan a large-scale change, then execute it in parallel across 5–30 isolated worktree agents that each open a PR.", inputHint: "<instruction>", aliases: [], action: { type: "prompt" } }] } };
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

// Claude Code's /batch: many worktree agents that each open a pull request, asked about first.
it("asks before Claude Code's /batch is sent, and sends it only when run", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button", { name: /Parser work/ })[0]);
  await screen.findByText("The parser splits on spaces.");
  const box = screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  fireEvent.change(box, { target: { value: "/batch replace lodash with native code" } });
  fireEvent.keyDown(box, { key: "Enter" });
  const asked = await screen.findByRole("dialog", { name: "Run /batch?" });
  expect(asked.textContent).toContain("each opens a pull request");
  expect(api.call).not.toHaveBeenCalledWith("turn.start", expect.anything());
  // Cancelled: nothing sent, the words kept.
  fireEvent.click(within(asked).getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("dialog", { name: "Run /batch?" })).toBeNull();
  expect(box.value).toBe("/batch replace lodash with native code");
  expect(api.call).not.toHaveBeenCalledWith("turn.start", expect.anything());
  // Run: sent as Claude Code's own command.
  fireEvent.keyDown(box, { key: "Enter" });
  fireEvent.click(within(await screen.findByRole("dialog", { name: "Run /batch?" })).getByRole("button", { name: "Run /batch" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ sessionId: "s1", prompt: "/batch replace lodash with native code" })));
});
