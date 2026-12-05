// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { SessionCommand } from "./generated/SessionCommand";
import type { SessionEvent } from "./generated/SessionEvent";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), listen: vi.fn(), map: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  listenAgentd: api.listen,
  agentWorkspacePath: api.map,
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const commands: SessionCommand[] = [
  { name: "cd", description: "Change this conversation's working directory", inputHint: "<path>", aliases: [], action: { type: "change_directory" } },
  { name: "pwd", description: "Show this conversation's working directory", aliases: [], action: { type: "show_working_directory" } },
];
const events: SessionEvent[] = [
  { sessionId: "s1", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "Look at the parser", attachments: [] } },
  { sessionId: "s1", seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "The parser splits on spaces." } },
  { sessionId: "s1", seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
];
/** Where the conversation works, as its service writes it: `/…` in WSL, `C:\…` on Windows. */
let folder = "/projects/alpha";
/** session.changeDirectory's answer, or its refusal. */
let move: (params: Record<string, unknown>) => unknown;

function saved(): DurableSession {
  return { sessionId: "s1", workspaceRoot: "alpha", workspacePath: folder, agent: "codex", agentVersion: "test", transport: "native",
    title: "Parser work", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
}

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  folder = "/projects/alpha";
  move = (params) => ({ sessionId: "s1", workspacePath: `${folder}/${String(params.path)}`, workspaceRoot: "alpha", projectId: "alpha", projectAdded: false });
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.map.mockImplementation(async (path: string) => ({ ok: true, path: `/mnt/c/${path.slice(3).replaceAll("\\", "/")}` }));
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
      projects: [{ workspaceRoot: "alpha", workspacePath: folder, lastOpenedAtUnixMs: 2 }], sessions: [saved()] };
    if (method === "session.open") return { agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
      snapshot: { sessionId: "s1", workspaceRoot: "alpha", workspacePath: folder, transport: "native", runtime: "ready", seq: 3, configOptions: [], commands, turns: [{ turnId: "t1", status: "completed" }] } };
    if (method === "session.events") return { events, hasMore: false, snapshotSeq: 3, compactedPrefixOmitted: false };
    if (method === "session.changeDirectory") return move(params);
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function openAndType(text: string) {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button", { name: /Parser work/ })[0]);
  await screen.findByText("The parser splits on spaces.");
  const box = screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  fireEvent.change(box, { target: { value: text } });
  fireEvent.keyDown(box, { key: "Enter" });
  return box;
}

const moves = () => api.call.mock.calls.filter(([method]) => method === "session.changeDirectory").map(([, params]) => params);

// /cd and /pwd (session.changeDirectory): the conversation goes on in another folder, its Agent's conversation kept.
it("moves the conversation to a folder given after /cd, and says where it works now", async () => {
  const box = await openAndType("/cd sub");
  expect(await screen.findByText("This conversation now works in /projects/alpha/sub.")).toBeTruthy();
  expect(moves()).toEqual([{ sessionId: "s1", path: "sub" }]);
  // The sidebar is read again, for the project the conversation is listed under.
  expect(api.call.mock.calls.filter(([method]) => method === "state.snapshot").length).toBeGreaterThan(1);
  expect(box.value).toBe("");
  // Nothing went to the Agent as a message.
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
});

it("asks before adding a folder of no project as one, and moves there once told to", async () => {
  move = (params) => {
    if (!params.addProject) throw new Error("remote RPC error -32055: This folder does not belong to a project. Add it as a project to change directories.");
    return { sessionId: "s1", workspacePath: "/elsewhere/app", workspaceRoot: "beta", projectId: "beta", projectAdded: true };
  };
  await openAndType("/cd \"/elsewhere/app\"");
  const dialog = await screen.findByRole("dialog", { name: "Add this folder as a project?" });
  expect(dialog.textContent).toContain("/elsewhere/app");
  fireEvent.click(screen.getByRole("button", { name: "Add as project and move" }));
  expect(await screen.findByText("This conversation now works in /elsewhere/app, added as a project.")).toBeTruthy();
  expect(moves()).toEqual([{ sessionId: "s1", path: "/elsewhere/app" }, { sessionId: "s1", path: "/elsewhere/app", addProject: true }]);
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add this folder as a project?" })).toBeNull());
});

it("says why the service would not move the conversation", async () => {
  move = () => { throw new Error("remote RPC error -32046: Wait for the conversation to finish its current work before changing directories."); };
  await openAndType("/cd sub");
  expect((await screen.findByRole("alert")).textContent).toContain("Wait for the conversation to finish its current work before changing directories.");
});

it("names a Windows folder as WSL does for a conversation in WSL, through the host", async () => {
  await openAndType("/cd C:\\Users\\me\\app");
  await waitFor(() => expect(moves()).toEqual([{ sessionId: "s1", path: "/mnt/c/Users/me/app" }]));
  expect(api.map).toHaveBeenCalledWith("C:\\Users\\me\\app", "wsl");
});

// The Windows service reads `/home/me/app` as `\home\me\app` on its own drive.
it("refuses a WSL folder for a conversation on Windows rather than move it to another folder of that name", async () => {
  folder = "C:\\work\\alpha";
  await openAndType("/cd /home/me/app");
  expect((await screen.findByRole("alert")).textContent).toContain("This conversation runs on Windows: give a Windows folder");
  expect(moves()).toEqual([]);
});

it("says where the conversation works for /pwd", async () => {
  await openAndType("/pwd");
  expect(await screen.findByText("This conversation works in /projects/alpha.")).toBeTruthy();
  expect(moves()).toEqual([]);
});
