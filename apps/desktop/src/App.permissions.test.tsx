// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";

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

const claude: AgentDescriptor = { id: "claude", name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "claude", agentVersion: "test", transport: "native", title: "Conversation a", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const opened: CreateSessionResponse = {
  agent: { id: "claude", name: "Claude Code", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions: [], turns: [], acceptsImagePrompts: true,
    commands: [
      { name: "permissions", description: "Add or remove Claude Code permission rules", aliases: ["allowed-tools"], action: { type: "manage_permissions" } },
      { name: "memory", description: "Edit Claude Code's CLAUDE.md files and switch its auto memory", aliases: [], action: { type: "manage_memory_files" } },
      { name: "add-dir", description: "Let Claude Code reach a folder besides the workspace", inputHint: "[path]", aliases: [], action: { type: "add_directory" } },
    ] },
};

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  const state: GetDurableStateResponse = {
    schemaVersion: 1,
    settings: { preferredAgent: "claude", hiddenBuiltinAgents: [], builtinAgentOrder: ["claude", "codex", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [claude] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened;
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "agent.permissions.read") return { agent: "claude", workspacePath: "/projects/alpha", files: [] };
    if (method === "session.directories.read") return { sessionId: "a", directories: [], running: true };
    if (method === "session.memoryFiles.read") return { sessionId: "a", files: [{ kind: "project", path: "/projects/alpha/CLAUDE.md", label: "Project instructions", exists: false, imported: false }], autoMemory: { enabled: false, toggleable: true, status: "off" }, memories: [] };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

it("opens Claude Code's permission rules for /permissions, and sends nothing as a prompt", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Claude Code/ }));
  const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  await waitFor(() => expect(composer().disabled).toBe(false));
  fireEvent.change(composer(), { target: { value: "/perm" } });
  const menu = await screen.findByRole("listbox");
  expect(within(menu.closest(".command-menu")!).getByText("Opens Claude Code's permission rules. Nothing is sent as a prompt.")).toBeTruthy();
  fireEvent.change(composer(), { target: { value: "/permissions" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  expect(await screen.findByRole("dialog", { name: "Permission rules · Claude Code" })).toBeTruthy();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.permissions.read", { agent: "claude", workspacePath: "/projects/alpha" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue")).toBe(false);
  expect(composer().value).toBe("");
});

async function openConversation() {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Claude Code/ }));
  const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  await waitFor(() => expect(composer().disabled).toBe(false));
  return composer;
}

it("opens Claude Code's instruction files for /memory, and sends nothing as a prompt", async () => {
  const composer = await openConversation();
  fireEvent.change(composer(), { target: { value: "/mem" } });
  const menu = await screen.findByRole("listbox");
  expect(within(menu.closest(".command-menu")!).getByText("Opens Claude Code's instruction files and auto memory. Nothing is sent as a prompt.")).toBeTruthy();
  fireEvent.change(composer(), { target: { value: "/memory" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  expect(await screen.findByRole("dialog", { name: "Memory · Claude Code" })).toBeTruthy();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.memoryFiles.read", { sessionId: "a" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue")).toBe(false);
  expect(composer().value).toBe("");
});

it("opens the folders for /add-dir, with the folder it names ready to add", async () => {
  const composer = await openConversation();
  fireEvent.change(composer(), { target: { value: "/add-dir ../shared" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  const dialog = await screen.findByRole("dialog", { name: "Permission rules · Claude Code" });
  expect(within(dialog).getByRole("tab", { name: "Folders" }).getAttribute("aria-selected")).toBe("true");
  expect(within(dialog).getByRole<HTMLInputElement>("textbox", { name: "Folder" }).value).toBe("../shared");
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.directories.read", { sessionId: "a" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue" || method === "session.directories.change")).toBe(false);
  expect(composer().value).toBe("");
});
