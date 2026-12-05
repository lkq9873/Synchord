// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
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

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native", title: "Conversation a", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const opened: CreateSessionResponse = {
  agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions: [], turns: [], acceptsImagePrompts: true,
    commands: [
      { name: "memories", description: "Manage Codex memory defaults and reset saved memories", aliases: [], action: { type: "manage_memories" } },
      { name: "agents", description: "Show this conversation's subagents", aliases: ["agent", "subagents"], action: { type: "show_subagents" } },
    ] },
};

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  const state: GetDurableStateResponse = {
    schemaVersion: 1,
    settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened;
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.memories.read") return { settings: { enabled: true, useMemories: true, generateMemories: false } };
    if (method === "session.memory.read") return { memory: { status: "available", summary: "Keeps replies short." } };
    if (method === "session.subagents.list") return { subagents: [], subagentsOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    if (method === "session.focus") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });

/**
 * `/memories` opens Codex's memory settings (C7). Codex refuses it as a
 * prompt, and it is not one: nothing is sent to the model, typed or chosen.
 */
it("opens Codex's memory settings for /memories and sends nothing to the model", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  await waitFor(() => expect(composer().disabled).toBe(false));

  fireEvent.change(composer(), { target: { value: "/memories" } });
  const menu = await screen.findByRole("listbox");
  expect(within(menu.closest(".command-menu")!).getByText("Opens Codex's memory settings. Nothing is sent as a prompt.")).toBeTruthy();
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  const dialog = await screen.findByRole("dialog", { name: "Codex memories" });
  await waitFor(() => expect(within(dialog).getByRole<HTMLInputElement>("checkbox", { name: /^Create memories/ }).checked).toBe(false));
  expect(api.call).toHaveBeenCalledWith("session.memories.read", { sessionId: "a" });
  expect(composer().value).toBe("");
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue" || method === "turn.steer")).toBe(false);
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("dialog", { name: "Codex memories" })).toBeNull();
});

/**
 * The memory a conversation uses: from the sidebar's
 * menu of a running Codex conversation, read when it opens; a conversation
 * not running is not offered it (the read never starts one).
 */
it("shows the memory a running Codex conversation uses from its menu", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: "Session actions for Conversation a" }));
  expect(screen.queryByRole("button", { name: "Memory this conversation uses" })).toBeNull();
  fireEvent.keyDown(document.body, { key: "Escape" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  await waitFor(() => expect(composer().disabled).toBe(false));
  fireEvent.click(screen.getByRole("button", { name: "Session actions for Conversation a" }));
  fireEvent.click(await screen.findByRole("button", { name: "Memory this conversation uses" }));
  const dialog = await screen.findByRole("dialog", { name: "Memory this conversation uses" });
  expect(await within(dialog).findByText("Keeps replies short.")).toBeTruthy();
  expect(api.call).toHaveBeenCalledWith("session.memory.read", { sessionId: "a" });
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
});

/** `/agents` and its aliases show Codex's subagents in the panel (C8). */
it("shows the subagents for /subagents in a panel tab, with nothing sent to the model", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  await waitFor(() => expect(composer().disabled).toBe(false));
  fireEvent.change(composer(), { target: { value: "/subagents" } });
  await screen.findByRole("listbox");
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  expect(await screen.findByRole("tab", { name: "Subagents", selected: true })).toBeTruthy();
  expect(await screen.findByText(/No subagents yet; Codex's appear here/)).toBeTruthy();
  expect(api.call).toHaveBeenCalledWith("session.subagents.list", { sessionId: "a" });
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue" || method === "turn.steer")).toBe(false);
});
