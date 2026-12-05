// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { SessionConfigOption } from "./generated/SessionConfigOption";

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

const MODES = [{ value: "ask", name: "Ask before edits" }, { value: "always-approve", name: "Full access" }, { value: "read-only", name: "Read only" }];
/** Grok Build's approval, fixed when its process starts: a launch choice. */
const grok: AgentDescriptor = {
  id: "grok", name: "Grok Build", available: true, capabilities: ["launch_permission_mode"], models: [], reasoningEfforts: [], permissionModes: MODES,
};
const PLAYGROUND = "/home/u/collab-playground";

/** In a conversation it is a new conversation's to change. */
const permission = (mode: string): SessionConfigOption => ({
  id: "permission_mode", name: "Permission mode", category: "mode", currentValue: mode, changeBehavior: "new_session", choices: MODES,
});

function saved(sessionId: string): DurableSession {
  return { sessionId, workspaceRoot: "playground", workspacePath: PLAYGROUND, agent: "grok", agentVersion: "1.0.62", transport: "native",
    title: "", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
}

let state: GetDurableStateResponse;
let created = 0;
const creations = () => api.call.mock.calls.filter(([method]) => method === "session.create").map(([, params]) => params as Record<string, unknown>);

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  created = 0;
  state = {
    schemaVersion: 1,
    settings: { preferredAgent: "grok", hiddenBuiltinAgents: [], builtinAgentOrder: ["grok", "claude", "codex", "antigravity", "muse"] },
    projects: [{ workspaceRoot: "playground", workspacePath: PLAYGROUND, lastOpenedAtUnixMs: 2 }],
    sessions: [],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [grok] };
    if (method === "state.snapshot") return state;
    if (method === "session.create") {
      const sessionId = `created-${++created}`;
      state = { ...state, sessions: [...state.sessions, saved(sessionId)] };
      return { agent: { id: "grok", name: "Grok Build", version: "1.0.62", protocolVersion: 1 }, openedExisting: false, nativeResumed: false,
        interruptedTurn: false, pendingApprovalsDropped: false,
        snapshot: { sessionId, workspaceRoot: "playground", workspacePath: PLAYGROUND, transport: "native", runtime: "ready", seq: 0,
          configOptions: [permission(String(params.permissionMode ?? "ask"))], commands: [], turns: [], acceptsImagePrompts: false } };
    }
    if (method === "turn.start") return { turnId: "t1" };
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "run.list") return { runs: [] };
    if (method === "review.list") return { reviews: [] };
    if (method === "schedule.list") return { tasks: [], activeRuns: [] };
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    if (method === "session.skills") return { sessionId: params.sessionId, entries: [], supportsSteering: true };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method === "workspace.listDirectory") return { entries: [] };
    if (method === "agent.health") return { agents: [] };
    if (method === "agent.startOptions") return { options: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "session.update") {
      // The title it takes from its first message, on the saved record.
      state = { ...state, sessions: state.sessions.map((each) => each.sessionId === params.sessionId ? { ...each, ...params } as DurableSession : each) };
      return state.sessions.find((each) => each.sessionId === params.sessionId);
    }
    if (method === "settings.update" || method === "session.focus") return params;
    return {};
  });
});
afterEach(cleanup);

/** The start page's approval control, and one of its modes. */
function chooseStartMode(name: string) {
  fireEvent.click(document.querySelector<HTMLButtonElement>(".new-conversation .composer-mode-trigger")!);
  fireEvent.click(screen.getByRole("button", { name: new RegExp(`^${name}`) }));
}
const startModeLabel = () => document.querySelector<HTMLButtonElement>(".new-conversation .composer-mode-trigger")?.textContent;

it("starts the conversation once a dangerous launch mode is confirmed, with the message that was sent", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  chooseStartMode("Full access");
  fireEvent.change(document.querySelector<HTMLTextAreaElement>(".new-conversation textarea")!, { target: { value: "Fix the flaky test" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(dialog.textContent).toContain("Grok Build · always-approve");
  expect(creations()).toHaveLength(0);
  fireEvent.click(within(dialog).getByRole("checkbox"));
  await act(async () => { fireEvent.click(within(dialog).getByRole("button", { name: "Enable this mode" })); });
  // Confirmed is sent: no second press of Send.
  await waitFor(() => expect(creations()).toHaveLength(1));
  expect(creations()[0]).toMatchObject({ agent: "grok", permissionMode: "always-approve" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ sessionId: "created-1", prompt: "Fix the flaky test" })));
  expect(screen.queryByRole("alertdialog")).toBeNull();
});

it("cancelling the warning starts nothing and keeps what was typed", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  chooseStartMode("Full access");
  fireEvent.change(document.querySelector<HTMLTextAreaElement>(".new-conversation textarea")!, { target: { value: "Fix the flaky test" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  const dialog = await screen.findByRole("alertdialog");
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("alertdialog")).toBeNull();
  expect(creations()).toHaveLength(0);
  expect(document.querySelector<HTMLTextAreaElement>(".new-conversation textarea")?.value).toBe("Fix the flaky test");
});

it("starts a new conversation in the approval mode chosen for it in the last one", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(creations()).toHaveLength(1));
  // In the conversation the mode is a new conversation's: choosing one opens the start page on it.
  const trigger = await waitFor(() => {
    const found = document.querySelector<HTMLButtonElement>(".composer-configuration-mode .composer-mode-trigger");
    expect(found).toBeTruthy();
    return found!;
  });
  fireEvent.click(trigger);
  expect(screen.getByText("New session only")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: /^Read only/ }));
  await screen.findByRole("button", { name: "Open without a message" });
  expect(startModeLabel()).toBe("Read only");
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(creations()).toHaveLength(2));
  expect(creations()[1]).toMatchObject({ agent: "grok", permissionMode: "read-only" });
});

/**
 * Every Agent's own default in Synchord is its full access (review round 16's
 * N1): a conversation started with no mode picked is asked about it once for
 * that Agent, and is not asked again (for the public
 * build). Cancelling remembers nothing.
 */
it("asks once before the first conversation in an Agent's full-access default, and remembers the answer", async () => {
  const fullFirst: AgentDescriptor = { ...grok, permissionModes: [MODES[1], MODES[0], MODES[2]] };
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method === "agent.list" ? { agents: [fullFirst] } : answer(method, params));
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(startModeLabel()).toBe("Full access");
  const box = () => document.querySelector<HTMLTextAreaElement>(".new-conversation textarea")!;
  fireEvent.change(box(), { target: { value: "Fix the flaky test" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  let dialog = await screen.findByRole("alertdialog");
  expect(dialog.textContent).toContain("This is how Grok Build starts in Synchord when no mode is picked.");
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(creations()).toHaveLength(0);
  expect(localStorage.getItem("synchord.defaultFullAccessAccepted.v1")).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  dialog = await screen.findByRole("alertdialog");
  fireEvent.click(within(dialog).getByRole("checkbox"));
  await act(async () => { fireEvent.click(within(dialog).getByRole("button", { name: "Enable this mode" })); });
  await waitFor(() => expect(creations()).toHaveLength(1));
  // Its own default: the service is sent no mode, as before.
  expect(creations()[0].permissionMode).toBeUndefined();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ sessionId: "created-1", prompt: "Fix the flaky test" })));

  // The next conversation starts unasked.
  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  fireEvent.click(await screen.findByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(creations()).toHaveLength(2));
  expect(screen.queryByRole("alertdialog")).toBeNull();
});
