// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { GrokSettings } from "./generated/GrokSettings";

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

const grok: AgentDescriptor = { id: "grok", name: "Grok Build", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "g", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "grok", agentVersion: "1.0.89", transport: "acp", title: "Conversation g", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
// The pages of Grok Build's own commands, as the service lists them (acp_session.rs).
const opened: CreateSessionResponse = {
  agent: { id: "grok", name: "Grok Build", version: "1.0.89", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: "g", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "acp", runtime: "ready", seq: 0, configOptions: [], turns: [], acceptsImagePrompts: true,
    commands: [
      { name: "settings", description: "Read and change Grok Build's config.toml", aliases: [], action: { type: "manage_grok_settings" } },
      { name: "import-claude", description: "Preview Claude Code settings to copy into Grok Build", aliases: [], action: { type: "import_grok_claude" } },
      { name: "permissions", description: "Add or remove Grok Build's allow, ask and deny permission rules", aliases: ["permission-rules"], action: { type: "manage_permissions" } },
    ] },
};
const settings: GrokSettings = {
  keys: [{ key: "compat.claude.rules", kind: "boolean", description: "Read Claude Code's rules.", defaultValue: true, scopes: ["user", "project"],
    takesEffect: "Read from the user config.toml when the Grok agent process starts. A running agent does not pick up a change. A project .grok/config.toml copy is stored and shown, and Grok Build 1.0.89 does not apply it.", projectApplies: false }],
  values: { "compat.claude.rules": true },
  sources: [{ scope: "user", path: "/home/u/.grok/config.toml", applied: true, values: {} }, { scope: "project", path: "/projects/alpha/.grok/config.toml", applied: false, values: {} }],
  note: "",
};

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  const state: GetDurableStateResponse = {
    schemaVersion: 1,
    settings: { preferredAgent: "grok", hiddenBuiltinAgents: [], builtinAgentOrder: ["grok", "claude", "codex", "antigravity", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [grok] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened;
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.grokSettings.read") return settings;
    if (method === "agent.permissions.read") return { agent: "grok", workspacePath: "/projects/alpha", files: [
      { scope: "user", path: "/home/u/.grok/config.toml", exists: true, allow: ["Read(src/**)"], ask: [], deny: [], droppedRules: [], rules: [], additionalDirectories: [], applied: true },
    ] };
    if (method === "session.grokImport.preview") return { empty: false, message: "Found Claude settings to import:", items: [{ kind: "mcp", name: "fixture" }], warnings: [], note: "" };
    if (method === "session.skills") return { sessionId: "g", entries: [], supportsSteering: true };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    if (method === "run.list") return { runs: [] };
    if (method === "schedule.list") return { tasks: [], activeRuns: [] };
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    if (method === "nativeHistory.list") return { sessions: [] };
    if (method === "workspace.listDirectory") return { entries: [] };
    if (method === "agent.health") return { agents: [] };
    return {};
  });
});
afterEach(cleanup);

async function openConversation() {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation g.*Grok Build/ }));
  const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  await waitFor(() => expect(composer().disabled).toBe(false));
  return composer;
}

it("opens Grok Build's config.toml for /settings, and sends nothing as a prompt", async () => {
  const composer = await openConversation();
  fireEvent.change(composer(), { target: { value: "/sett" } });
  const menu = await screen.findByRole("listbox");
  expect(within(menu).getByText("/settings")).toBeTruthy();
  fireEvent.change(composer(), { target: { value: "/settings" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  const dialog = await screen.findByRole("dialog", { name: "Grok Build settings" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.grokSettings.read", { sessionId: "g" }));
  expect(await within(dialog).findByText("compat.claude.rules")).toBeTruthy();
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue")).toBe(false);
  expect(composer().value).toBe("");
});

it("opens the preview of Claude Code's settings for /import-claude, read at once, and writes nothing", async () => {
  const composer = await openConversation();
  fireEvent.change(composer(), { target: { value: "/import-claude" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  const dialog = await screen.findByRole("dialog", { name: "Import settings into Grok Build" });
  expect(await within(dialog).findByText("fixture")).toBeTruthy();
  expect(api.call).toHaveBeenCalledWith("session.grokImport.preview", { sessionId: "g" });
  expect(api.call.mock.calls.some(([method]) => method === "session.grokImport.run" || method === "turn.start" || method === "turn.enqueue")).toBe(false);
  expect(composer().value).toBe("");
});

it("opens Grok Build's permission rules for /permissions, its config.toml's own, and sends nothing as a prompt", async () => {
  const composer = await openConversation();
  fireEvent.change(composer(), { target: { value: "/permissions" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  const dialog = await screen.findByRole("dialog", { name: "Permission rules · Grok Build" });
  expect(await within(dialog).findByText("Read(src/**)")).toBeTruthy();
  expect(api.call).toHaveBeenCalledWith("agent.permissions.read", { agent: "grok", workspacePath: "/projects/alpha" });
  expect(api.call.mock.calls.some(([method]) => method === "session.directories.read" || method === "turn.start" || method === "turn.enqueue")).toBe(false);
  expect(composer().value).toBe("");
});
