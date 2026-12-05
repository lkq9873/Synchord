// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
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

const claude: AgentDescriptor = { id: "claude", name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "claude", agentVersion: "2.1.329", transport: "native",
  title: "Parser work", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
// The first message was sent on Sonnet alone, the conversation on Opus.
const events: SessionEvent[] = [
  { sessionId: "s1", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "Look at the parser", attachments: [] } },
  { sessionId: "s1", seq: 2, turnId: "t1", event: { type: "turn_model_selected", modelForTurn: "sonnet" } },
  { sessionId: "s1", seq: 3, turnId: "t1", event: { type: "agent_message_chunk", text: "The parser splits on spaces." } },
  { sessionId: "s1", seq: 4, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
];
const model = (changeBehavior: "live" | "new_session") => ({ id: "model", name: "Model", category: "model", currentValue: "opus", changeBehavior,
  choices: [{ value: "opus", name: "Opus 5.5" }, { value: "sonnet", name: "Sonnet 5.5" }] });
let modelChange: "live" | "new_session" = "live";

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  modelChange = "live";
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [claude] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "claude", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [saved] };
    if (method === "turn.start") return { turnId: "t2" };
    if (method === "session.open") return { agent: { id: "claude", name: "Claude Code", version: "2.1.329", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
      snapshot: { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 4, configOptions: [model(modelChange)], turns: [{ turnId: "t1", status: "completed", modelForTurn: "sonnet" }],
        commands: [{ name: "model", description: "Choose the model", inputHint: "<model>", aliases: ["m"], action: { type: "set_config_option", config_id: "model" } }] } };
    if (method === "session.events") return { events, hasMore: false, snapshotSeq: 4, compactedPrefixOmitted: false };
    if (method === "session.searchOccurrences") return { occurrences: [], revision: "r", searchedThroughSeq: 4, compactedPrefixOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function openConversation() {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button", { name: /Parser work/ })[0]);
  await screen.findByText("The parser splits on spaces.");
  return screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
}

// One message on another model: `/model <model> <message>`.
it("sends the words after /model <model> on that model alone, says so above them, and marks the message", async () => {
  const box = await openConversation();
  // A message sent so before: its model beside it, by its name in the menu.
  const mark = screen.getByTitle("This message was sent on Sonnet 5.5");
  expect(mark.textContent).toBe("Sonnet 5.5");
  // Typed: what this message goes on, back to what, and what it costs.
  fireEvent.change(box, { target: { value: "/model sonnet fix the typo in README" } });
  const note = screen.getByRole("note");
  expect(note.textContent).toContain("This message on Sonnet 5.5, then back to Opus 5.5");
  expect(note.textContent).toContain("without its cache");
  fireEvent.keyDown(box, { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ sessionId: "s1", prompt: "fix the typo in README", modelForTurn: "sonnet" })));
  // The model alone, and the conversation's own model, are no one-turn message.
  fireEvent.change(box, { target: { value: "/model opus look again" } });
  expect(screen.queryByText(/This message on/)).toBeNull();
});

it("says in words that a model chosen at the start takes no message of its own", async () => {
  modelChange = "new_session";
  const box = await openConversation();
  fireEvent.change(box, { target: { value: "/model sonnet fix the typo" } });
  expect(screen.queryByText(/This message on/)).toBeNull();
  fireEvent.keyDown(box, { key: "Enter" });
  expect(await screen.findByText("Claude Code can only select a model when creating a new conversation.")).toBeTruthy();
  expect(api.call).not.toHaveBeenCalledWith("turn.start", expect.anything());
});

// `!` and a command: Synchord runs it in the conversation's folder; said before it is sent.
it("says a message that begins with ! runs as a shell command", async () => {
  const box = await openConversation();
  fireEvent.change(box, { target: { value: "! ls -la" } });
  expect(screen.getByRole("note").textContent).toBe("Runs as a shell command in this conversation's folder. The Agent sees its output with your next message.");
  fireEvent.change(box, { target: { value: "!" } });
  expect(screen.queryByRole("note")).toBeNull();
  fireEvent.change(box, { target: { value: "look at ! here" } });
  expect(screen.queryByRole("note")).toBeNull();
});
