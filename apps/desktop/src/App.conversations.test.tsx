// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";

// Conversations without a cap: opened from their record, their Agent
// started when they are used, and given up by the service when idle out of
// view.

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

function saved(id: string): DurableSession {
  return { sessionId: id, workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native", title: `Conversation ${id}`, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
}

function opened(item: DurableSession, dormant: boolean): CreateSessionResponse {
  return {
    agent: { id: item.agent, name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: !dormant, interruptedTurn: false, pendingApprovalsDropped: false,
    ...(dormant ? { dormant: true } : {}),
    snapshot: { sessionId: item.sessionId, workspaceRoot: item.workspaceRoot, workspacePath: item.workspacePath, transport: item.transport, runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [{ turnId: "earlier", status: "completed" }] },
  };
}

let state: GetDurableStateResponse;
let notify: (notification: { method: string; params: unknown }) => void;

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  state = {
    schemaVersion: 1,
    settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved("a"), saved("b")],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockImplementation(async (_onRequest: unknown, onNotification: typeof notify) => {
    notify = onNotification;
    return () => undefined;
  });
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened(state.sessions.find((item) => item.sessionId === params.sessionId)!, params.deferStart === true);
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.focus") return {};
    if (method === "session.skills") return { skills: [] };
    if (method === "turn.start") return { turnId: "sent" };
    if (method === "team.get") return { team: { leadSessionId: params.sessionId, settings: { enabled: false, members: [], minutesPerHead: 30, worktrees: false }, leadRoute: "tool", heads: [] } };
    if (method === "settings.update") return { settings: state.settings };
    if (method === "session.update") return state.sessions.find((item) => item.sessionId === params.sessionId);
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function openConversation(id: string) {
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: new RegExp(`Conversation ${id}.*Codex`) }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.open", { sessionId: id, allowReplacement: false, deferStart: true }));
  return await screen.findByRole("textbox", { name: /Ask/ });
}

function starts(id: string) {
  return api.call.mock.calls.filter(([method, params]) => method === "session.open" && params.sessionId === id && !params.deferStart).length;
}

it("opens a conversation from its record and starts its Agent once the user types", async () => {
  render(<App />);
  const composer = await openConversation("a");
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
  expect(starts("a")).toBe(0);
  fireEvent.change(composer, { target: { value: "h" } });
  fireEvent.change(composer, { target: { value: "he" } });
  fireEvent.change(composer, { target: { value: "hello" } });
  await waitFor(() => expect(starts("a")).toBe(1));
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
  expect(starts("a")).toBe(1);
});

it("starts the Agent before sending, when the message is sent at once", async () => {
  api.call.mockImplementation(((answer) => async (method: string, params: Record<string, unknown>) => (
    // Typing starts nothing that finishes before the send.
    method === "session.open" && !params.deferStart ? new Promise((resolve) => setTimeout(() => resolve(answer(method, params)), 50)) : answer(method, params)
  ))(api.call.getMockImplementation()!));
  render(<App />);
  const composer = await openConversation("a");
  fireEvent.change(composer, { target: { value: "Summarise the parser" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  expect(await screen.findByText("Starting the Agent…")).toBeTruthy();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ sessionId: "a", prompt: "Summarise the parser" })));
  const methods = api.call.mock.calls.map(([method, params]) => method === "session.open" ? `open${params.deferStart ? "(record)" : ""}` : method);
  expect(methods.lastIndexOf("open")).toBeLessThan(methods.indexOf("turn.start"));
  expect(starts("a")).toBe(1);
});

it("tells the service which conversation is in view", async () => {
  render(<App />);
  await openConversation("a");
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.focus", { sessionId: "a" }));
  fireEvent.click(screen.getByRole("button", { name: /New session\s*Ctrl\+N/ }));
  await waitFor(() => expect(api.call.mock.calls.filter(([method]) => method === "session.focus").at(-1)?.[1]).toEqual({}));
});

it("starts a released conversation's Agent again when it is used", async () => {
  render(<App />);
  const composer = await openConversation("a");
  fireEvent.change(composer, { target: { value: "first" } });
  await waitFor(() => expect(starts("a")).toBe(1));
  await act(async () => { notify({ method: "session.released", params: { sessionId: "a" } }); });
  fireEvent.change(composer, { target: { value: "first and more" } });
  await waitFor(() => expect(starts("a")).toBe(2));
});

it("keeps background tasks out of the conversation, behind a mark that opens them in the dock", async () => {
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    const result = await answer(method, params);
    if (method !== "session.open") return result;
    return { ...result, snapshot: { ...result.snapshot, tasks: { observing: true, items: [{ id: "build", description: "cargo build", ambient: false, status: "running" }], liveBackground: [{ id: "build", description: "cargo build", ambient: false }] } } };
  });
  render(<App />);
  const composer = await openConversation("a");
  // Started, the conversation's tasks are observed.
  fireEvent.change(composer, { target: { value: "hi" } });
  await waitFor(() => expect(starts("a")).toBe(1));
  expect(screen.queryByText("cargo build")).toBeNull();
  fireEvent.click(await screen.findByRole("button", { name: "Background: 1 running in the background" }));
  expect(await screen.findByRole("region", { name: "Tasks" })).toBeTruthy();
  expect(screen.getByText("cargo build")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Stop task: cargo build" })).toBeTruthy();
});

// What finished is cleared from the list on this computer, and with nothing
// left to see the mark goes (after Claude's desktop).
it("clears what finished from the background view on this computer alone, and the mark with it", async () => {
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    const result = await answer(method, params);
    if (method !== "session.open") return result;
    return { ...result, snapshot: { ...result.snapshot, tasks: { observing: true, liveBackground: [], items: [{ id: "build", description: "cargo build", kind: "local_bash", ambient: false, status: "completed", exitCode: 0 }] } } };
  });
  render(<App />);
  const composer = await openConversation("a");
  fireEvent.change(composer, { target: { value: "hi" } });
  await waitFor(() => expect(starts("a")).toBe(1));
  fireEvent.click(await screen.findByRole("button", { name: "Background: nothing running; open to see what ran" }));
  // Finished, it is folded under Completed.
  expect(await screen.findByRole("button", { name: /^Completed 1/ })).toBeTruthy();
  expect(screen.queryByText("cargo build")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Clear completed tasks" }));
  expect(await screen.findByText("Nothing runs in the background of this conversation.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /^Background:/ })).toBeNull();
  expect(api.call.mock.calls.some(([method]) => String(method).startsWith("task."))).toBe(false);
  expect(JSON.parse(localStorage.getItem("synchord.desktop.clearedBackgroundTasks.v1")!)).toEqual({ a: ["task:build"] });
});

/** The Agent's start, or a turn's, held until the test lets it go. */
function held(method: string, skip: (params: Record<string, unknown>) => boolean = () => false) {
  let release = () => undefined as void;
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (called: string, params: Record<string, unknown>) => {
    if (called !== method || skip(params)) return answer(called, params);
    await new Promise<void>((resolve) => { release = resolve; });
    return answer(called, params);
  });
  return () => release();
}

it("keeps a message unsent when it is stopped while its Agent starts", async () => {
  const release = held("session.open", (params) => params.deferStart === true);
  render(<App />);
  const composer = await openConversation("a") as HTMLTextAreaElement;
  fireEvent.change(composer, { target: { value: "Summarise the parser" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  expect(await screen.findByText("Starting the Agent…")).toBeTruthy();
  // No turn yet, but Stop is there, and kept for the message.
  fireEvent.click(screen.getByRole("button", { name: "Stop" }));
  expect((screen.getByRole("button", { name: "Stopping…" }) as HTMLButtonElement).disabled).toBe(true);
  await act(async () => { release(); });
  await waitFor(() => expect(composer.value).toBe("Summarise the parser"));
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
  expect(screen.getByRole("button", { name: "Send prompt" })).toBeTruthy();
});

it("stops a turn that was stopped while it started, once it has an id", async () => {
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method === "turn.cancel" ? { cancelled: true } : answer(method, params));
  const release = held("turn.start");
  render(<App />);
  const composer = await openConversation("a");
  fireEvent.change(composer, { target: { value: "Summarise the parser" } });
  await waitFor(() => expect(starts("a")).toBe(1));
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ prompt: "Summarise the parser" })));
  fireEvent.click(screen.getByRole("button", { name: "Stop" }));
  await act(async () => { release(); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.cancel", { sessionId: "a", turnId: "sent" }));
});

// A-012: a file is read in the background; switching conversations meanwhile
// must not deliver it to the one shown when the read finishes.
it("keeps a file read in the background with the conversation it was added to", async () => {
  render(<App />);
  await openConversation("a");
  let finish!: (text: string) => void;
  const file = new File(["secret of a"], "notes-a.txt", { type: "text/plain" });
  Object.defineProperty(file, "text", { value: () => new Promise<string>((resolve) => { finish = resolve; }) });
  const input = document.querySelector<HTMLInputElement>("input[type=file]")!;
  fireEvent.change(input, { target: { files: [file] } });
  fireEvent.click(screen.getByRole("button", { name: /Conversation b.*Codex/ }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.open", { sessionId: "b", allowReplacement: false, deferStart: true }));
  await screen.findByRole("textbox", { name: /Ask/ });
  await act(async () => { finish("secret of a"); await new Promise((resolve) => setTimeout(resolve, 0)); });
  expect(screen.queryByText("notes-a.txt")).toBeNull();
  // Back in a, it is there.
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  expect(await screen.findByText("notes-a.txt")).toBeTruthy();
});

// An Agent process that ends mid-turn never ends the turn: the
// composer waited on it, queuing every message, until the conversation was
// opened again.
it("ends a turn whose Agent exits, and starts the Agent again for the next message", async () => {
  render(<App />);
  const composer = await openConversation("a");
  fireEvent.change(composer, { target: { value: "first" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ sessionId: "a", prompt: "first" })));
  await act(async () => { notify({ method: "session.event", params: { event: { sessionId: "a", seq: 1, turnId: "sent", event: { type: "turn_started", prompt: "first", attachments: [] } } } }); });
  expect(await screen.findByRole("button", { name: "Stop" })).toBeTruthy();
  const started = starts("a");

  await act(async () => { notify({ method: "session.event", params: { event: { sessionId: "a", seq: 2, turnId: "sent", event: { type: "agent_exited", exit_code: null } } } }); });
  await waitFor(() => expect(screen.queryByRole("button", { name: "Stop" })).toBeNull());

  fireEvent.change(composer, { target: { value: "again" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ sessionId: "a", prompt: "again" })));
  expect(starts("a")).toBe(started + 1);
});

/**
 * A turn that ends at once -- a command Synchord answers, a Claude Code /loop
 * it schedules -- can end before its `turn.start` answer arrives. It was then
 * drawn running for good, the composer queuing every message.
 */
it("does not draw a turn running when it ended before its start was answered", async () => {
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method !== "turn.start") return answer(method, params);
    // The whole turn is heard before the answer to its start.
    notify({ method: "session.event", params: { event: { sessionId: "a", seq: 1, turnId: "sent", event: { type: "turn_started", prompt: "check the deploy", attachments: [] } } } });
    notify({ method: "session.event", params: { event: { sessionId: "a", seq: 2, turnId: "sent", event: { type: "command_output", text: "Scheduled." } } } });
    notify({ method: "session.event", params: { event: { sessionId: "a", seq: 3, turnId: "sent", event: { type: "turn_completed", status: "completed", stop_reason: "client_command" } } } });
    await new Promise((resolve) => setTimeout(resolve, 10));
    return { turnId: "sent" };
  });
  render(<App />);
  const composer = await openConversation("a");
  fireEvent.change(composer, { target: { value: "check the deploy" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ sessionId: "a", prompt: "check the deploy" })));
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 30)); });
  expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
  expect(screen.getByRole("button", { name: "Send prompt" })).toBeTruthy();
});
