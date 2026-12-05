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

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native",
  title: "Parser work", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const events: SessionEvent[] = [
  { sessionId: "s1", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "Look at the parser", attachments: [] } },
  { sessionId: "s1", seq: 2, turnId: "t1", event: { type: "agent_thought_chunk", text: "The parser splits on spaces first.\n\nThen it trims each word." } },
  { sessionId: "s1", seq: 3, turnId: "t1", event: { type: "tool_call", tool_call_id: "read-1", title: "Read parser.ts", status: "completed", kind: "read" } },
  { sessionId: "s1", seq: 4, turnId: "t1", event: { type: "agent_message_chunk", text: "It splits on spaces." } },
  { sessionId: "s1", seq: 5, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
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
      snapshot: { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 5, configOptions: [], commands: [], turns: [{ turnId: "t1", status: "completed" }] } };
    if (method === "session.events") return { events, hasMore: false, snapshotSeq: 5, compactedPrefixOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method === "review.list") return { reviews: [] };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function chooseView(name: string) {
  fireEvent.click(screen.getByRole("button", { name: "Session actions for Parser work" }));
  fireEvent.click(await screen.findByRole("button", { name: "Transcript view" }));
  const choices = await screen.findByRole("group", { name: "Transcript view" });
  fireEvent.click(within(choices).getByRole("button", { name }));
}

/**
 * The transcript views (after Claude desktop's): a conversation
 * opens in the default from Settings, Thinking, each thought one line;
 * Verbose from its menu opens every thought and step, the finished turn's
 * work too; Normal shows no thinking. The choice is that conversation's.
 */
it("shows a conversation in the view chosen from its menu, and keeps it for that conversation", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button", { name: /Parser work/ })[0]);
  await screen.findByText("It splits on spaces.");
  // Thinking: the finished turn's work is folded under its line; opened, the thought is one line.
  expect(document.querySelector(".quiet-thought")).toBeNull();
  fireEvent.click(document.querySelector<HTMLButtonElement>(".turn-fold")!);
  expect(document.querySelector(".quiet-thought-line")?.textContent).toBe("ThinkingThe parser splits on spaces first.");
  expect(document.querySelector(".quiet-thought-body")).toBeNull();

  await chooseView("Verbose");
  await waitFor(() => expect(document.querySelector(".quiet-thought-body")?.textContent?.replace(/\s+/g, " ")).toBe("The parser splits on spaces first. Then it trims each word."));
  expect(JSON.parse(localStorage.getItem("synchord.transcriptViews.v1") ?? "{}")).toEqual({ s1: "verbose" });
  // The menu says which is this conversation's.
  fireEvent.click(screen.getByRole("button", { name: "Session actions for Parser work" }));
  fireEvent.click(await screen.findByRole("button", { name: "Transcript view" }));
  expect(within(await screen.findByRole("group", { name: "Transcript view" })).getByRole("button", { name: "Verbose" }).getAttribute("aria-current")).toBe("true");
  fireEvent.click(within(screen.getByRole("group", { name: "Transcript view" })).getByRole("button", { name: "Normal" }));
  await waitFor(() => expect(document.querySelector(".quiet-thought")).toBeNull());
  expect(screen.getByText("It splits on spaces.")).toBeTruthy();
});

// The three views from the keyboard, as Claude desktop's Ctrl+O.
it("goes round the open conversation's views on Ctrl+O, from the composer too, and leaves a terminal's alone", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  // No conversation is being read yet.
  fireEvent.keyDown(document.body, { key: "o", ctrlKey: true });
  expect(localStorage.getItem("synchord.transcriptViews.v1")).toBeNull();

  fireEvent.click(screen.getAllByRole("button", { name: /Parser work/ })[0]);
  await screen.findByText("It splits on spaces.");
  const chosen = () => JSON.parse(localStorage.getItem("synchord.transcriptViews.v1") ?? "{}") as Record<string, string>;
  const field = document.querySelector<HTMLTextAreaElement>(".composer textarea")!;

  // Thinking, the default, goes to Verbose: the thought is open.
  fireEvent.keyDown(field, { key: "o", ctrlKey: true });
  await waitFor(() => expect(document.querySelector(".quiet-thought-body")).not.toBeNull());
  expect(chosen()).toEqual({ s1: "verbose" });
  // Then Normal: no thinking.
  fireEvent.keyDown(field, { key: "o", ctrlKey: true });
  await waitFor(() => expect(document.querySelector(".quiet-thought")).toBeNull());
  expect(chosen()).toEqual({ s1: "normal" });
  // And back to Thinking.
  fireEvent.keyDown(field, { key: "o", ctrlKey: true });
  await waitFor(() => expect(chosen()).toEqual({ s1: "thinking" }));

  // A terminal's Ctrl+O is the program's in it.
  const terminal = document.createElement("div");
  terminal.className = "xterm";
  document.body.append(terminal);
  fireEvent.keyDown(terminal, { key: "o", ctrlKey: true });
  terminal.remove();
  expect(chosen()).toEqual({ s1: "thinking" });
});
