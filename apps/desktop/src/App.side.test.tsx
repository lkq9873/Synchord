// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { SessionEvent } from "./generated/SessionEvent";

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

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native", title: "Conversation a", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const opened: CreateSessionResponse = {
  agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions: [], turns: [], acceptsImagePrompts: true,
    commands: [{ name: "side", description: "Ask a side question", inputHint: "[question]", aliases: ["btw"], action: { type: "open_side_conversation" } }] },
};
const sideEvent = (seq: number, event: SessionEvent["event"]): SessionEvent => ({ sessionId: "side-1", seq, turnId: "st1", event });

let notify: (notification: { method: string; params: unknown }) => void;
// The side agentd holds for the conversation, as `session.side.current` reads it.
let current: unknown;
// What the service says of a side it opens, and the sides it keeps with "a".
let retention: unknown;
let savedList: DurableSession[];
let state: GetDurableStateResponse;
let request: (request: { id: number; method: string; params: unknown }) => void;

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  current = undefined;
  retention = undefined;
  savedList = [];
  state = {
    schemaVersion: 1,
    settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockImplementation(async (onRequest: typeof request, onNotification: typeof notify) => {
    request = onRequest;
    notify = onNotification;
    return () => undefined;
  });
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened;
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.side.open") {
      return { side: { parentSessionId: "a", snapshot: { ...opened.snapshot, sessionId: "side-1", commands: [] }, events: [sideEvent(1, { type: "turn_started", prompt: String(params.prompt), attachments: [] })], eventsOmitted: false, ...(retention ? { retention } : {}) }, turnId: "st1" };
    }
    if (method === "session.side.list") return { sides: savedList, warnings: [] };
    if (method === "session.side.reopen") {
      return { side: { parentSessionId: "a", snapshot: { ...opened.snapshot, sessionId: String(params.sideSessionId), commands: [] }, events: [
        sideEvent(1, { type: "turn_started", prompt: "asked before it was put away", attachments: [] }),
        sideEvent(2, { type: "turn_completed", status: "completed", stop_reason: "end_turn" }),
      ], eventsOmitted: false, retention: { type: "saved" } } };
    }
    if (method === "session.side.delete") return { deleted: true };
    if (method === "session.side.close") return { closed: true };
    if (method === "session.side.current") return current ? { side: current } : {};
    if (method === "session.side.startTurn") return { turnId: "st2" };
    // Ending a side shows the panel tab beside it, which may be Changes.
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function openConversation() {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  await waitFor(() => expect(composer().disabled).toBe(false));
  return composer();
}

/**
 * `/side` and `/btw` fork a temporary Codex conversation (C5). The question
 * must never become the parent's own prompt, and the side's answer must never
 * land in the parent's transcript.
 */
it("asks /btw on the side, in the panel, and keeps the answer out of the conversation", async () => {
  const composer = await openConversation();
  fireEvent.change(composer, { target: { value: "/si" } });
  // A model call, but no turn of this conversation: the menu says so.
  const menu = await screen.findByRole("listbox");
  expect(within(menu.closest(".command-menu")!).getByText("Opens a side chat: asks Codex about this conversation without adding to it.")).toBeTruthy();
  fireEvent.change(composer, { target: { value: "/btw why does the pool time out?" } });
  await act(async () => { fireEvent.keyDown(composer, { key: "Enter" }); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.side.open", { sessionId: "a", prompt: "why does the pool time out?" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue")).toBe(false);
  expect(composer.value).toBe("");
  const panel = await screen.findByRole("region", { name: "Side chat" });
  expect(screen.getByRole("tab", { name: "Side chat", selected: true })).toBeTruthy();
  expect(within(panel).getByText("why does the pool time out?")).toBeTruthy();

  await act(async () => notify({ method: "session.sideEvent", params: { parentSessionId: "a", event: sideEvent(2, { type: "agent_message_chunk", text: "Retries open a new connection each time." }) } }));
  expect(within(panel).getByText("Retries open a new connection each time.")).toBeTruthy();
  // One copy: in the side panel, none in the conversation.
  expect(screen.getAllByText("Retries open a new connection each time.")).toHaveLength(1);
  expect(within(panel).getByRole("button", { name: "Stop" })).toBeTruthy();
});

it("names a side's approval by the conversation it came from, and ends the side on request", async () => {
  const composer = await openConversation();
  fireEvent.change(composer, { target: { value: "/side check the config" } });
  await act(async () => { fireEvent.keyDown(composer, { key: "Enter" }); });
  await screen.findByRole("region", { name: "Side chat" });
  await act(async () => request({ id: 7, method: "approval.request", params: { approvalId: "ap1", sessionId: "side-1", turnId: "st1", title: "Run cat config.toml", options: [{ optionId: "allow", label: "Allow" }] } }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText(/Side chat of Conversation a/)).toBeTruthy();
  await act(async () => notify({ method: "approval.dismiss", params: { approvalId: "ap1" } }));

  fireEvent.click(within(screen.getByRole("region", { name: "Side chat" })).getByRole("button", { name: "End" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.side.close", { sessionId: "a", sideSessionId: "side-1" }));
  expect(screen.queryByRole("tab", { name: "Side chat" })).toBeNull();
});

it("finds the side a reloaded window lost, and asks there rather than opening another", async () => {
  current = { parentSessionId: "a", snapshot: { ...opened.snapshot, sessionId: "side-1", commands: [] }, eventsOmitted: false, events: [
    sideEvent(1, { type: "turn_started", prompt: "asked before the reload", attachments: [] }),
    sideEvent(2, { type: "agent_message_chunk", text: "An answer from before the reload." }),
    sideEvent(3, { type: "turn_completed", status: "completed", stop_reason: "end_turn" }),
  ] };
  const composer = await openConversation();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.side.current", { sessionId: "a" }));
  // Closed, the panel still says a side chat is open.
  fireEvent.click(await screen.findByRole("button", { name: "Side chat" }));
  const panel = await screen.findByRole("region", { name: "Side chat" });
  expect(within(panel).getByText("An answer from before the reload.")).toBeTruthy();
  fireEvent.change(composer, { target: { value: "/side and the retry limit?" } });
  await act(async () => { fireEvent.keyDown(composer, { key: "Enter" }); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.side.startTurn", { sessionId: "a", sideSessionId: "side-1", prompt: "and the retry limit?" }));
  expect(api.call.mock.calls.some(([method]) => method === "session.side.open" || method === "turn.start")).toBe(false);
});

/**
 * The service holds every Agent's side, not only Codex's: an Antigravity
 * conversation's saved side, open before the window was reloaded, is found
 * the same way (its `/btw` from 2026-11-18).
 */
it("finds an Antigravity conversation's side a reloaded window lost too", async () => {
  const antigravity: AgentDescriptor = { ...codex, id: "antigravity", name: "Antigravity" };
  state.sessions = [{ ...saved, agent: "antigravity" }];
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [codex, antigravity] };
    if (method === "session.open") return { ...opened, agent: { ...opened.agent, id: "antigravity", name: "Antigravity" } };
    return answer(method, params);
  });
  current = { parentSessionId: "a", snapshot: { ...opened.snapshot, sessionId: "side-1", commands: [] }, eventsOmitted: false, retention: { type: "saved" }, events: [
    sideEvent(1, { type: "turn_started", prompt: "asked before the reload", attachments: [] }),
    sideEvent(2, { type: "agent_message_chunk", text: "An answer from before the reload." }),
    sideEvent(3, { type: "turn_completed", status: "completed", stop_reason: "end_turn" }),
  ] };
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Antigravity/ }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.side.current", { sessionId: "a" }));
  fireEvent.click(await screen.findByRole("button", { name: "Side chat" }));
  const panel = await screen.findByRole("region", { name: "Side chat" });
  expect(within(panel).getByText("An answer from before the reload.")).toBeTruthy();
});

const keptSide: DurableSession = { ...saved, sessionId: "side-1", title: "Why the pool times out", attachedToSessionId: "a", createdAtUnixMs: 5, updatedAtUnixMs: 6 };

/**
 * A saved side: Close puts it away
 * into its conversation's list, from which it opens again where it was;
 * Delete, asked twice, removes it for good. It is never a row of the sidebar.
 */
it("puts a saved side away, opens it again from the list, and deletes it only when asked twice", async () => {
  retention = { type: "saved" };
  // Codex lists its saved sides among the service's conversations too.
  state.sessions = [saved, keptSide];
  const composer = await openConversation();
  fireEvent.change(composer, { target: { value: "/btw why does the pool time out?" } });
  await act(async () => { fireEvent.keyDown(composer, { key: "Enter" }); });
  const panel = await screen.findByRole("region", { name: "Side chat" });
  expect(within(panel).getByText(/It is kept with the conversation: Close puts it away/)).toBeTruthy();

  // Closed, it is the conversation's to open again: the tab lists it.
  savedList = [keptSide];
  fireEvent.click(within(panel).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.side.close", { sessionId: "a", sideSessionId: "side-1" }));
  await waitFor(() => expect(api.call.mock.calls.filter(([method]) => method === "session.side.list").length).toBeGreaterThanOrEqual(2));
  // Put away, the panel closes; its header still offers the side chats.
  fireEvent.click(await screen.findByRole("button", { name: /Side chat/ }));
  const list = await screen.findByRole("region", { name: "Saved side chats" });
  expect(within(list).getByText("Why the pool times out")).toBeTruthy();
  // Not a conversation of its own in the sidebar.
  expect(screen.queryByRole("button", { name: /Why the pool times out.*Codex/ })).toBeNull();

  fireEvent.click(within(list).getByRole("button", { name: "Open" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.side.reopen", { sessionId: "a", sideSessionId: "side-1" }));
  const reopened = await screen.findByRole("region", { name: "Side chat" });
  expect(within(reopened).getByText("asked before it was put away")).toBeTruthy();

  // Delete asks first; Keep leaves it as it was.
  fireEvent.click(within(reopened).getByRole("button", { name: "Delete" }));
  fireEvent.click(within(reopened).getByRole("button", { name: "Keep" }));
  expect(api.call.mock.calls.some(([method]) => method === "session.side.delete")).toBe(false);
  savedList = [];
  fireEvent.click(within(reopened).getByRole("button", { name: "Delete" }));
  fireEvent.click(within(within(reopened).getByRole("group", { name: "Delete this side chat for good?" })).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.side.delete", { sessionId: "a", sideSessionId: "side-1" }));
  await waitFor(() => expect(screen.queryByRole("region", { name: "Side chat" })).toBeNull());
});

it("says why a side is not kept, and ends it as before", async () => {
  retention = { type: "temporary", reason: "This side was requested as temporary; it cannot be reopened after closing." };
  const composer = await openConversation();
  fireEvent.change(composer, { target: { value: "/side check the config" } });
  await act(async () => { fireEvent.keyDown(composer, { key: "Enter" }); });
  const panel = await screen.findByRole("region", { name: "Side chat" });
  expect(within(panel).getByText("Not kept: This side was requested as temporary; it cannot be reopened after closing.")).toBeTruthy();
  expect(within(panel).queryByRole("button", { name: "Delete" })).toBeNull();
  fireEvent.click(within(panel).getByRole("button", { name: "End" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.side.close", { sessionId: "a", sideSessionId: "side-1" }));
  await waitFor(() => expect(screen.queryByRole("tab", { name: /Side chat/ })).toBeNull());
});
