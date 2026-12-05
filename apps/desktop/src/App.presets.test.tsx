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

// `/presets`: ten kept prompts in the `/` menu.
it("keeps a prompt in a slot from /presets, starting from the last message sent, and fills the box with it", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button", { name: /Parser work/ })[0]);
  await screen.findByText("The parser splits on spaces.");
  const box = screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  fireEvent.change(box, { target: { value: "/pre" } });
  fireEvent.keyDown(box, { key: "Enter" });
  // The ten slots in place of the commands, the box holding the whole command.
  expect((box as HTMLTextAreaElement).value).toBe("/presets");
  const slots = screen.getByRole("listbox", { name: "Kept prompts" });
  expect(screen.getAllByRole("option").map((option) => option.textContent?.split(" · ")[0])).toEqual(["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"]);
  expect(slots.textContent).toContain("Empty");
  // An empty one: its editor, from the last message sent here.
  fireEvent.keyDown(box, { key: "1" });
  const editor = screen.getByRole("dialog", { name: "Kept prompt 1" });
  expect((within(editor).getByRole("textbox", { name: "Prompt" }) as HTMLTextAreaElement).value).toBe("Look at the parser");
  fireEvent.change(within(editor).getByRole("textbox", { name: "Name" }), { target: { value: "Parser" } });
  fireEvent.click(within(editor).getByRole("button", { name: "Keep" }));
  expect(screen.queryByRole("dialog", { name: "Kept prompt 1" })).toBeNull();
  expect(JSON.parse(localStorage.getItem("synchord.desktop.promptSlots.v1")!).slots[0]).toEqual({ name: "Parser", text: "Look at the parser" });
  // Now kept: its key fills the box with it, to send or change.
  expect(screen.getByRole("listbox", { name: "Kept prompts" }).textContent).toContain("1 · Parser");
  fireEvent.keyDown(box, { key: "1" });
  expect((box as HTMLTextAreaElement).value).toBe("Look at the parser");
  expect(screen.queryByRole("listbox", { name: "Kept prompts" })).toBeNull();
  // A kept one is changed or deleted from its Change.
  fireEvent.change(box, { target: { value: "/presets" } });
  fireEvent.keyDown(box, { key: "Enter" });
  fireEvent.click(screen.getByRole("button", { name: "Change prompt 1" }));
  const kept = screen.getByRole("dialog", { name: "Kept prompt 1" });
  expect((within(kept).getByRole("textbox", { name: "Name" }) as HTMLInputElement).value).toBe("Parser");
  fireEvent.click(within(kept).getByRole("button", { name: "Delete" }));
  expect(JSON.parse(localStorage.getItem("synchord.desktop.promptSlots.v1")!).slots[0]).toBeNull();
  expect(screen.getAllByRole("option")[0].textContent).toContain("1 · Empty");
  // Still among the slots: Esc goes back from them to the commands.
  expect(screen.getByRole("listbox", { name: "Kept prompts" })).toBeTruthy();
  fireEvent.keyDown(box, { key: "Escape" });
  expect(screen.queryByRole("listbox", { name: "Kept prompts" })).toBeNull();
  await waitFor(() => expect(screen.getByRole("listbox", { name: "Commands and skills" })).toBeTruthy());
});
