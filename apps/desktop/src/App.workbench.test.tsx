// @vitest-environment jsdom
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import { StrictMode } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import App from "./App";
import { MIGRATION_RECONNECT_PAUSED } from "./connectionPreferences";
import { MIGRATION_IN_PROGRESS } from "./desktopMigration";
import { DESKTOP_MIGRATION_COPY } from "./i18n";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), disconnect: vi.fn(), companion: undefined as undefined | Parameters<typeof import("./rpc").listenCompanionRequests>[0] }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: api.disconnect,
  listenAgentd: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockImplementation(async (handlers) => { api.companion = handlers; return () => undefined; }),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

const agent: AgentDescriptor = {
  id: "codex", name: "Codex", available: true, capabilities: ["model_selection", "reasoning_effort"],
  models: ["catalog-model"], reasoningEfforts: ["low", "medium", "high"],
};
function saved(id: string, path: string): DurableSession {
  return { sessionId: id, workspaceRoot: path, workspacePath: path, agent: "codex", agentVersion: "test", transport: "native", title: `Conversation ${id}`, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
}
function opened(item: DurableSession): CreateSessionResponse {
  return { agent: { id: item.agent, name: item.agent === "claude" ? "Claude Code" : "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
    snapshot: { sessionId: item.sessionId, workspaceRoot: item.workspaceRoot, workspacePath: item.workspacePath, transport: "native", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [], acceptsImagePrompts: true } };
}
let state: GetDurableStateResponse;
let turnFailure: boolean;
let creationFailure: boolean;
let holdCreation: (() => Promise<void>) | undefined;
let holdTurn: (() => Promise<void>) | undefined;

beforeEach(() => {
  localStorage.clear();
  // These exercise steering with Enter; the default, queueing with each
  // message's own Send now, has its own test below.
  localStorage.setItem("synchord.desktop.followUp.v1", "steer");
  vi.clearAllMocks();
  turnFailure = false;
  creationFailure = false;
  holdCreation = undefined;
  holdTurn = undefined;
  state = { schemaVersion: 1, settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "a", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }, { workspaceRoot: "b", workspacePath: "/projects/beta", lastOpenedAtUnixMs: 1 }],
    sessions: [saved("a", "/projects/alpha"), saved("b", "/projects/beta")],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.disconnect.mockResolvedValue(undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [agent] };
    if (method === "state.snapshot") return state;
    if (method === "settings.update") { state = { ...state, settings: params.settings as GetDurableStateResponse["settings"] }; return { settings: state.settings }; }
    if (method === "session.open") return opened(state.sessions.find((item) => item.sessionId === params.sessionId)!);
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.create") {
      await holdCreation?.();
      if (creationFailure) throw new Error("Session setup failed");
      const item = { ...saved("created", String(params.workspacePath)), agent: params.agent as DurableSession["agent"], title: "" };
      state = { ...state, sessions: [...state.sessions, item] };
      return { ...opened(item), openedExisting: false, nativeResumed: false };
    }
    if (method === "turn.start") {
      await holdTurn?.();
      if (turnFailure) throw new Error("Send failed");
      return { turnId: "first-turn" };
    }
    if (method === "session.update") {
      const item = { ...state.sessions.find((item) => item.sessionId === params.sessionId)!, ...params } as DurableSession;
      state = { ...state, sessions: state.sessions.map((saved) => saved.sessionId === item.sessionId ? item : saved) };
      return item;
    }
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);


/** The start page's models, the top of its model menu. */
function openStartModels() {
  fireEvent.click(screen.getByTitle("Model and reasoning effort"));
}

it("discovers CLI history at connection and resumes an import only after Continue", async () => {
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true, nativeHistoryAgents: ["muse"] } });
  const identity = { agent: "muse", transport: "msp", nativeSessionId: "original-native" } as const;
  const summary = { identity, title: "CLI history example", workspacePath: "/projects/alpha", busy: false };
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "agent.list") return { agents: [agent, { ...agent, id: "muse", name: "Muse Code" }] };
    if (method === "nativeHistory.list") return { sessions: [summary] };
    if (method === "nativeHistory.read") return { session: summary, events: [], historyComplete: true, notes: [] };
    if (method === "nativeHistory.import") {
      const imported = { ...saved("imported", "/projects/alpha"), agent: "muse", transport: "msp", title: summary.title, nativeOrigin: identity } as DurableSession;
      state = { ...state, sessions: [...state.sessions, imported] };
      return { session: imported, alreadyImported: false };
    }
    if (method === "session.open" && params.sessionId === "imported") {
      return { ...opened(state.sessions.at(-1)!), agent: { id: "muse", name: "Muse Code", version: "fixture", protocolVersion: 1 } };
    }
    return original(method, params);
  });
  render(<App />);
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("nativeHistory.list", { agent: "muse" }));
  expect(api.call.mock.calls.some(([method]) => method === "session.open" || method === "session.create")).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  // History opens on Synchord's own conversations; the Agent's own is a source beside them.
  fireEvent.click(screen.getByRole("menuitem", { name: "History" }));
  fireEvent.click(within(screen.getByRole("navigation", { name: "Where from" })).getByRole("button", { name: /^Muse Code/ }));
  fireEvent.click(screen.getByRole("button", { name: /CLI history example/ }));
  await screen.findByText("No messages were included in this history.");
  expect(api.call.mock.calls.some(([method]) => method === "session.open" || method === "nativeHistory.import")).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.open", { sessionId: "imported", allowReplacement: false, deferStart: true }));
  expect(api.call).toHaveBeenCalledWith("nativeHistory.import", { identity });
  await screen.findByText("Muse Code · CLI");
  expect(api.call.mock.calls.some(([method]) => method === "session.create" || method === "turn.start")).toBe(false);
});

it("opens Settings from the application menu without reading account usage", async () => {
  render(<App />);
  await connect();
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: /Settings/ }));
  await screen.findByRole("dialog", { name: "General" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(api.call.mock.calls.some(([method]) => method === "agent.health" || method === "session.quota")).toBe(false);
});

/**
 * Settings opened on its second entry. Every plain way
 * in lands on the first, and the menu's heading opens the profile, which is
 * that entry's first card.
 */
it("opens Settings on its first entry from the shortcut too, and on the profile from the menu's heading", async () => {
  render(<App />);
  await connect();
  fireEvent.keyDown(document.body, { key: ",", ctrlKey: true });
  const settings = await screen.findByRole("dialog", { name: "General" });
  expect(within(settings).getByRole("tab", { name: "General", selected: true })).toBeTruthy();
  fireEvent.click(within(settings).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "General" })).toBeNull());
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: /Edit profile/ }));
  const profile = await screen.findByRole("dialog", { name: "General" });
  expect(within(profile).getAllByRole("heading", { level: 3 })[0].textContent).toBe("Profile");
});

it("opens Activity from a new tab without a session and returns to it after closing", async () => {
  const { container } = render(<App />);
  await connect();
  expect(screen.queryByRole("tab", { name: "Session" })).toBeNull();
  const header = within(container.querySelector<HTMLElement>(".workbench-header")!);
  fireEvent.click(header.getByRole("button", { name: "Show panel" }));
  fireEvent.click(screen.getByRole("button", { name: "New tab (Ctrl+Shift+B)" }));
  const page = screen.getByRole("region", { name: "New tab" });
  fireEvent.click(within(page).getByRole("button", { name: /^Activity/ }));
  // The choice takes the new tab's place.
  expect(screen.queryByRole("tab", { name: "New tab" })).toBeNull();
  expect(screen.getByRole("tab", { name: "Activity", selected: true })).toBeTruthy();
  expect(screen.getByRole("tab", { name: "Session", selected: true })).toBeTruthy();
  // Account health moved to the Agent status page; Overview repeated the
  // connection status.
  expect(screen.queryByRole("tab", { name: "Overview" })).toBeNull();
  expect(screen.queryByRole("tab", { name: "Health" })).toBeNull();
  fireEvent.click(screen.getByRole("tab", { name: "Logs" }));
  fireEvent.click(header.getByRole("button", { name: "Hide panel" }));
  expect(screen.queryByRole("tab", { name: "Logs" })).toBeNull();
  fireEvent.click(header.getByRole("button", { name: "Show panel" }));
  expect(screen.getByRole("tab", { name: "Logs", selected: true })).toBeTruthy();
  expect(api.call.mock.calls.some(([method]) => method === "session.create")).toBe(false);
});

/**
 * The header had an unnamed icon per panel view, and the user found a
 * first-time reader could not tell what any of them opened. The
 * views are named tabs in the panel now, and the header keeps one named
 * control for the panel.
 */
it("names the panel's views as its tabs, opens and closes them, with none left in the header", async () => {
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "workspace.listDirectory") return { entries: [{ path: "readme.txt", name: "readme.txt", kind: "file" }] };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    return original(method, params);
  });
  const { container } = render(<App />);
  await connect();
  await openSaved("a");
  const header = within(container.querySelector<HTMLElement>(".workbench-header")!);
  for (const name of ["Files", "Changes", "Browser", "Background", "Activity"]) expect(header.queryByRole("button", { name })).toBeNull();
  // Outside a repository there is no count, rather than a count of none.
  expect(header.queryByRole("button", { name: /^Changes/ })).toBeNull();
  fireEvent.click(header.getByRole("button", { name: "Show panel" }));
  // The panel opens on its first page, where every
  // tool is a tile; choosing one takes that tab's place.
  const tabs = () => screen.getAllByRole("tab").filter((tab) => tab.closest(".dock-tabs")).map((tab) => tab.textContent);
  expect(tabs()).toEqual(["New tab"]);
  fireEvent.click(within(screen.getByRole("region", { name: "New tab" })).getByRole("button", { name: /^Files/ }));
  expect(tabs()).toEqual(["Files"]);
  expect(screen.getByRole("tab", { name: "Files", selected: true })).toBeTruthy();
  await screen.findByText("readme.txt");
  fireEvent.click(screen.getByRole("button", { name: "New tab (Ctrl+Shift+B)" }));
  fireEvent.click(within(screen.getByRole("region", { name: "New tab" })).getByRole("button", { name: /^Changes/ }));
  expect(tabs()).toEqual(["Files", "Changes"]);
  fireEvent.click(screen.getByRole("tab", { name: "Files" }));
  expect(api.call).toHaveBeenCalledWith("workspace.listDirectory", { sessionId: "a", directory: undefined });
  fireEvent.click(screen.getByRole("tab", { name: "Changes" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("git.status", { sessionId: "a" }));
  expect(screen.getByRole("tabpanel", { name: "Changes" })).toBeTruthy();
  expect(screen.queryByText("readme.txt")).toBeNull();
  // The tabs move with the arrow keys, as tabs do.
  fireEvent.keyDown(screen.getByRole("tab", { name: "Changes" }), { key: "ArrowRight" });
  expect(screen.getByRole("tab", { name: "Files", selected: true })).toBeTruthy();
  fireEvent.keyDown(screen.getByRole("tab", { name: "Files" }), { key: "ArrowLeft" });
  fireEvent.click(header.getByRole("button", { name: "Hide panel" }));
  fireEvent.click(header.getByRole("button", { name: "Show panel" }));
  expect(screen.getByRole("tabpanel", { name: "Changes" })).toBeTruthy();
  // A new tab offers the tools that are not open; choosing one opens it there.
  fireEvent.click(screen.getByRole("button", { name: "New tab (Ctrl+Shift+B)" }));
  fireEvent.click(within(screen.getByRole("region", { name: "New tab" })).getByRole("button", { name: /^Background/ }));
  expect(screen.getAllByRole("tab").filter((tab) => tab.closest(".dock-tabs")).map((tab) => tab.textContent)).toEqual(["Files", "Changes", "Background"]);
  // Closing a tab shows the one beside it; closing the last closes the panel, which opens again on a new tab.
  fireEvent.click(screen.getByRole("button", { name: "Close Background" }));
  expect(screen.getByRole("tab", { name: "Changes", selected: true })).toBeTruthy();
  fireEvent.keyDown(screen.getByRole("tab", { name: "Changes" }), { key: "Delete" });
  fireEvent.click(screen.getByRole("button", { name: "Close Files" }));
  expect(header.getByRole("button", { name: "Show panel" })).toBeTruthy();
  expect(screen.queryAllByRole("tab").filter((tab) => tab.closest(".dock-tabs"))).toEqual([]);
  fireEvent.click(header.getByRole("button", { name: "Show panel" }));
  expect(screen.getAllByRole("tab").filter((tab) => tab.closest(".dock-tabs")).map((tab) => tab.textContent)).toEqual(["New tab"]);
  expect(screen.getByRole("region", { name: "New tab" })).toBeTruthy();
});

it("keeps New conversation beside the sidebar's button while the sidebar is away, and off the new-conversation page", async () => {
  const { container } = render(<App />);
  await connect();
  await openSaved("a");
  const header = () => within(container.querySelector<HTMLElement>(".workbench-header")!);
  // With the sidebar there, the header repeats neither of its controls.
  expect(header().queryByRole("button", { name: "Show navigation panel" })).toBeNull();
  expect(header().queryByRole("button", { name: /^New session/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Hide navigation panel" }));
  // Both stand at the header's start; nothing of them is among its actions,
  // where a filled button once stood against the window's own three.
  const leading = within(container.querySelector<HTMLElement>(".header-leading")!);
  expect(leading.getByRole("button", { name: "Show navigation panel" })).toBeTruthy();
  const fresh = leading.getByRole("button", { name: "New session" });
  expect(fresh.getAttribute("title")).toBe("New session (Ctrl+N)");
  expect(within(container.querySelector<HTMLElement>(".header-actions")!).queryByRole("button", { name: /New session/ })).toBeNull();
  fireEvent.click(fresh);
  await screen.findByRole("region", { name: "New session" });
  // The page it leads to offers the sidebar's button alone.
  expect(header().getByRole("button", { name: "Show navigation panel" })).toBeTruthy();
  expect(header().queryByRole("button", { name: /^New session/ })).toBeNull();
});
it("keeps a closed panel's change count in the header, and opens Changes from it", async () => {
  const original = api.call.getMockImplementation()!;
  let changes = [{ path: "a.ts", kind: "modified", staged: false, unstaged: true, status: " M" }, { path: "b.ts", kind: "untracked", staged: false, unstaged: true, status: "??" }];
  api.call.mockImplementation(async (method, params) => {
    if (method === "git.status") return { repository: true, branch: "main", revision: `r${changes.length}`, changes };
    if (method === "git.history") return { branches: [], commits: [] };
    return original(method, params);
  });
  const { container } = render(<App />);
  await connect();
  await openSaved("a");
  const header = within(container.querySelector<HTMLElement>(".workbench-header")!);
  fireEvent.click(await header.findByRole("button", { name: "Changes, 2" }));
  expect(screen.getByRole("tab", { name: "Changes, 2", selected: true })).toBeTruthy();
  // With the panel open the count is on its tab, not repeated in the header.
  expect(header.queryByRole("button", { name: "Changes, 2" })).toBeNull();
  // A read by the open view moves the tab's count with it.
  changes = changes.slice(0, 1);
  const refresh = screen.getByRole<HTMLButtonElement>("button", { name: "Refresh Git status" });
  await waitFor(() => expect(refresh.disabled).toBe(false));
  fireEvent.click(refresh);
  expect(await screen.findByRole("tab", { name: "Changes, 1", selected: true })).toBeTruthy();
});

it("keeps a reverted hunk's undo while its diff is read again", async () => {
  // Reverting a hunk reads the file's diff again; "Reading the file…" stood in
  // for the review meanwhile, and the review's undo went with it (seen in a release check).
  const original = api.call.getMockImplementation()!;
  const hunk = (id: string, header: string) => ({ id, layer: "unstaged", header, patch: `${header}\n-old ${id}\n+new ${id}\n` });
  let hunks = [hunk("h1", "@@ -1,6 +1,6 @@"), hunk("h2", "@@ -32,7 +32,7 @@")];
  let release: (() => void) | undefined;
  api.call.mockImplementation(async (method, params) => {
    if (method === "git.status") return { repository: true, branch: "main", revision: `r${hunks.length}`, changes: [{ path: "lines.txt", kind: "modified", staged: false, unstaged: true, status: " M" }] };
    if (method === "git.history") return { branches: [], commits: [] };
    if (method === "git.readDiff") {
      const answer = { path: "lines.txt", revision: `d${hunks.length}`, patch: hunks.map((each) => each.patch).join(""), truncated: false, hunks };
      // The read after the revert waits, so the review is seen while it reads.
      if (hunks.length === 1) await new Promise<void>((resolve) => { release = resolve; });
      return answer;
    }
    if (method === "git.discardHunk") {
      hunks = hunks.slice(1);
      return { status: { repository: true, revision: "r1", changes: [] }, summary: "", undoAvailable: true };
    }
    return original(method, params);
  });
  const { container } = render(<App />);
  await connect();
  await openSaved("a");
  fireEvent.click(await within(container.querySelector<HTMLElement>(".workbench-header")!).findByRole("button", { name: "Changes, 1" }));
  await waitFor(() => expect(container.querySelector(".git-change")).not.toBeNull());
  fireEvent.click(container.querySelector<HTMLButtonElement>(".git-change")!);
  await screen.findAllByText("@@ -1,6 +1,6 @@");
  fireEvent.click(screen.getAllByRole("button", { name: "Review revert" })[0]);
  fireEvent.click(screen.getByRole("button", { name: "Revert reviewed hunk" }));
  expect(await screen.findByText("Reverted one hunk in lines.txt.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Undo" })).toBeTruthy();
  await waitFor(() => expect(release).toBeDefined());
  act(() => release!());
  await waitFor(() => expect(screen.queryAllByText("@@ -1,6 +1,6 @@")).toHaveLength(0));
  expect(screen.getByText("Reverted one hunk in lines.txt.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Undo" })).toBeTruthy();
});

it("opens a retired route as history without a composer or a replacement claim", async () => {
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    const result = await original(method, params);
    if (method === "session.open") return { ...result, nativeResumed: false, unavailableReason: "Codex ACP transport has been retired.", snapshot: { ...result.snapshot, transport: "acp", runtime: "exited" } };
    return result;
  });
  render(<App />);
  await connect();
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  await screen.findByText(/This conversation is available as history/);
  expect(screen.queryByRole("textbox", { name: /Describe a task|Ask the agent/ })).toBeNull();
  expect(screen.queryByRole("button", { name: "Send prompt" })).toBeNull();
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "session.create")).toBe(false);
  expect(screen.queryByText(/started.*new.*conversation/i)).toBeNull();
});
const composer = () => screen.getByRole("textbox", { name: /Ask the agent, paste or drop files…|Describe a task, ask a question, or share an idea…/ }) as HTMLTextAreaElement;
async function connect() {
  // The opening connection is automatic; tests wait for it rather than clicking.
  await screen.findByRole("button", { name: "Open without a message" });
}
async function openSaved(id: string) {
  fireEvent.click(screen.getByRole("button", { name: new RegExp(`Conversation ${id}.*(?:Codex|Claude Code|Grok Build|Muse Code|Antigravity)`) }));
  await waitFor(() => expect(screen.queryByRole("region", { name: "New session" })).toBeNull());
  await waitFor(() => expect(composer().disabled).toBe(false));
}

const skillEntry = (sessionId: string) => ({ invocation: { reference: { sessionId, id: "native:review" }, name: "review-project", kind: "skill" as const }, description: "Review this project", inputHint: "<subject>" });
function withSkills(supportsSteering = true, running = false) {
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "agent.list") return { agents: [agent, { ...agent, id: "claude", name: "Claude Code" }, { ...agent, id: "grok", name: "Grok Build" }, { ...agent, id: "muse", name: "Muse Code" }, { ...agent, id: "antigravity", name: "Antigravity" }] };
    if (method === "session.skills") return { sessionId: params.sessionId, entries: [skillEntry(params.sessionId)], supportsSteering };
    if (method === "turn.enqueue") return { queued: [{ id: "q1", prompt: params.prompt, queuedAtUnixMs: 1, skill: skillEntry(params.sessionId).invocation }] };
    if (method === "turn.steer") return { accepted: true };
    const result = await original(method, params);
    if (method === "session.open" && running) return { ...result, snapshot: { ...result.snapshot, runtime: "running", acceptsTurnSteering: true, turns: [{ turnId: "active-turn", status: "running" }] } };
    return result;
  });
}

it.each(["codex", "claude", "grok", "muse", "antigravity"] as const)("selects and sends an explicit skill with a transcript label for %s", async (kind) => {
  state.sessions[0].agent = kind;
  withSkills();
  render(<App />);
  await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/review" } });
  fireEvent.click(await screen.findByRole("option", { name: /\/review-project/ }));
  expect(composer().value).toBe("");
  fireEvent.change(composer(), { target: { value: "/context literal argument" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", { sessionId: "a", prompt: "/context literal argument", attachments: [], skill: skillEntry("a").invocation.reference }));
  await screen.findByText("/context literal argument");
  expect(screen.getByText("/review-project").closest(".user-message")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Remove selected skill" })).toBeNull();
});

it("restores a refused skill with its arguments and keeps selections in their own session drafts", async () => {
  withSkills(); turnFailure = true;
  let release!: () => void;
  holdTurn = () => new Promise<void>((resolve) => { release = resolve; });
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/" } });
  fireEvent.click(await screen.findByRole("option", { name: /\/review-project/ }));
  fireEvent.change(composer(), { target: { value: "my arguments" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(composer().disabled).toBe(true));
  await act(async () => release());
  await screen.findByText("Send failed");
  expect(composer().value).toBe("my arguments");
  expect(screen.getByRole("button", { name: "Remove selected skill" })).toBeTruthy();
  await openSaved("b");
  expect(screen.queryByRole("button", { name: "Remove selected skill" })).toBeNull();
  await openSaved("a");
  expect(composer().value).toBe("my arguments");
  expect(screen.getByRole("button", { name: "Remove selected skill" })).toBeTruthy();
});

// As Claude's desktop has it: Enter while the Agent works queues the
// message, and the queued message's own Send now puts it into the turn.
it("queues a message sent while the Agent works, and sends it into the turn on Send now", async () => {
  localStorage.removeItem("synchord.desktop.followUp.v1");
  withSkills(true, true);
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "turn.enqueue") return { queued: [{ id: "q1", prompt: params.prompt, queuedAtUnixMs: 1 }] };
    if (method === "turn.steerQueued") return { queued: [] };
    return original(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "also check the tests" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.enqueue", expect.objectContaining({ sessionId: "a", prompt: "also check the tests" })));
  expect(api.call.mock.calls.some(([method]) => method === "turn.steer")).toBe(false);
  fireEvent.click(await screen.findByRole("button", { name: "Send now: also check the tests" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.steerQueued", expect.objectContaining({ sessionId: "a", queuedId: "q1" })));
});

// A stopped or failed turn keeps its queue (Stop means stop); the first
// waiting message is still sent, as the next turn, without retyping it.
it("sends the first waiting message as the next turn when no turn runs", async () => {
  localStorage.removeItem("synchord.desktop.followUp.v1");
  state = { ...state, sessions: state.sessions.map((item) => item.sessionId === "a" ? { ...item, queuedPrompts: [
    { id: "q1", prompt: "also check the tests", queuedAtUnixMs: 1 }, { id: "q2", prompt: "then push", queuedAtUnixMs: 2 }] } : item) };
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "turn.startNextQueued") return { turnId: "next-turn", queued: [{ id: "q2", prompt: "then push", queuedAtUnixMs: 2 }] };
    return original(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  fireEvent.click(await screen.findByRole("button", { name: "Send as the next turn: also check the tests" }));
  // Only the first in line offers it; the rest wait their turn behind it.
  expect(screen.queryByRole("button", { name: "Send as the next turn: then push" })).toBeNull();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.startNextQueued", { sessionId: "a" }));
  await waitFor(() => expect(screen.queryByRole("button", { name: /^Send as the next turn/ })).toBeNull());
});

// Electron has no window.prompt ("prompt() is not supported", seen in the
// packaged build on 2026-10-24): a waiting message is edited where it is.
it("edits a waiting message in place, keeping it on Enter and dropping the edit on Escape", async () => {
  state = { ...state, sessions: state.sessions.map((item) => item.sessionId === "a" ? { ...item, queuedPrompts: [{ id: "q1", prompt: "check the tests", queuedAtUnixMs: 1 }] } : item) };
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "turn.editQueued") return { queued: [{ id: "q1", prompt: params.prompt, queuedAtUnixMs: 1 }] };
    return original(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  fireEvent.doubleClick(await screen.findByText("check the tests"));
  fireEvent.change(screen.getByRole("textbox", { name: "Edit this queued message" }), { target: { value: "check the tests\nand the build" } });
  fireEvent.keyDown(screen.getByRole("textbox", { name: "Edit this queued message" }), { key: "Escape" });
  expect(screen.queryByRole("textbox", { name: "Edit this queued message" })).toBeNull();
  expect(api.call.mock.calls.some(([method]) => method === "turn.editQueued")).toBe(false);
  fireEvent.doubleClick(screen.getByText("check the tests"));
  fireEvent.change(screen.getByRole("textbox", { name: "Edit this queued message" }), { target: { value: "check the tests\nand the build" } });
  fireEvent.keyDown(screen.getByRole("textbox", { name: "Edit this queued message" }), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.editQueued", { sessionId: "a", queuedId: "q1", prompt: "check the tests\nand the build" }));
});

it.each([true, false])("carries an argument-free skill through supported steering or queue (steering: %s)", async (supportsSteering) => {
  withSkills(supportsSteering, true);
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/" } });
  fireEvent.click(await screen.findByRole("option", { name: /\/review-project/ }));
  fireEvent.keyDown(composer(), { key: "Enter", code: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith(supportsSteering ? "turn.steer" : "turn.enqueue", { sessionId: "a", prompt: "", skill: skillEntry("a").invocation.reference, ...(supportsSteering ? { turnId: "active-turn" } : {}) }));
  expect(screen.queryByRole("button", { name: "Remove selected skill" })).toBeNull();
});

function withCommands(commands: unknown[], configOptions: unknown[] = []) {
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.setConfigOption") return { configOptions };
    const result = await original(method, params);
    if (method === "session.open") return { ...result, snapshot: { ...result.snapshot, commands, configOptions } };
    return result;
  });
}
const compact = { name: "compact", description: "Compact this Codex thread's context", aliases: [], action: { type: "compact_session" } };

it("finds commands and skills in one / menu and runs the chosen command from the keyboard", async () => {
  withSkills();
  withCommands([compact]);
  render(<App />); await connect(); await openSaved("a");
  // Skills are found where commands are; there is no separate picker to open.
  expect(screen.queryByRole("button", { name: "Skills" })).toBeNull();
  fireEvent.change(composer(), { target: { value: "/" } });
  const list = await screen.findByRole("listbox", { name: "Commands and skills" });
  await within(list).findByRole("option", { name: /\/review-project/ });
  expect(within(list).getByRole("group", { name: /Commands/ })).toBeTruthy();
  expect(within(list).getByRole("group", { name: /Skills/ })).toBeTruthy();
  const first = composer().getAttribute("aria-activedescendant");
  fireEvent.keyDown(composer(), { key: "ArrowDown" });
  expect(composer().getAttribute("aria-activedescendant")).not.toBe(first);
  fireEvent.keyDown(composer(), { key: "Escape" });
  expect(screen.queryByRole("listbox", { name: "Commands and skills" })).toBeNull();
  // Deleting the slash and typing it again opens the menu again.
  fireEvent.change(composer(), { target: { value: "" } });
  fireEvent.change(composer(), { target: { value: "/" } });
  expect(await screen.findByRole("listbox", { name: "Commands and skills" })).toBeTruthy();
  fireEvent.change(composer(), { target: { value: "/comp" } });
  expect(await screen.findByRole("listbox", { name: "Commands and skills" })).toBeTruthy();
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", { sessionId: "a", prompt: "/compact", attachments: [] }));
  expect(api.call.mock.calls.filter(([method]) => method === "turn.start")).toHaveLength(1);
});

it("mentions a workspace file from the @ menu at the caret, without sending", async () => {
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "workspace.suggestFiles") {
      const query = (params as { query: string }).query;
      return { suggestions: query === "ma" ? [{ path: "src/main.rs" }, { path: "docs/main", directory: true }] : [{ path: "docs", directory: true }], truncated: false };
    }
    return original(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "Look at @ma" } });
  const list = await screen.findByRole("listbox", { name: "Files" });
  await within(list).findByRole("option", { name: /main\.rs/ });
  expect(api.call).toHaveBeenCalledWith("workspace.suggestFiles", { sessionId: "a", query: "ma" });
  fireEvent.keyDown(composer(), { key: "ArrowDown" });
  fireEvent.keyDown(composer(), { key: "ArrowUp" });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(composer().value).toBe("Look at @src/main.rs "));
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
  // Escape closes the menu for that text.
  fireEvent.change(composer(), { target: { value: "Look at @src/main.rs and @do" } });
  await screen.findByRole("listbox", { name: "Files" });
  fireEvent.keyDown(composer(), { key: "Escape" });
  expect(screen.queryByRole("listbox", { name: "Files" })).toBeNull();
});

it("opens Codex's rewind from the / menu, its files left as they are, and its experimental features", async () => {
  withCommands([
    { name: "rewind", description: "Take the conversation back to before a message; files stay as they are", aliases: [], action: { type: "rewind_conversation" } },
    { name: "experimental", description: "Switch Codex's experimental features on or off", aliases: [], action: { type: "manage_experimental_features" } },
  ]);
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.experimentalFeatures.read") return { features: [] };
    return original(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/rewi" } });
  const list = await screen.findByRole("listbox", { name: "Commands and skills" });
  fireEvent.click(await within(list).findByRole("option", { name: /\/rewind/ }));
  // The rewind dialog, or that there is no message to rewind to: never a prompt.
  expect(await screen.findByText(/There is no message of yours to rewind to yet|Files stay as they are: Codex keeps no checkpoints of them\./)).toBeTruthy();
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
  fireEvent.change(composer(), { target: { value: "/experimental" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  expect(await screen.findByRole("dialog", { name: "Experimental features" })).toBeTruthy();
  // Read once the dialog has rendered, which a loaded machine can delay.
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.experimentalFeatures.read", { sessionId: "a" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
});

it("answers Synchord's own commands in the desktop, never as a prompt", async () => {
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/rename Release checklist" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  // A name the person gives is theirs: nothing says otherwise of it.
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.update", { sessionId: "a", title: "Release checklist" }));
  expect(composer().value).toBe("");
  fireEvent.change(composer(), { target: { value: "/new" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await screen.findByRole("region", { name: "New session" });
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "session.create")).toBe(false);
});

it("refuses an unknown command instead of sending it to the model", async () => {
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/nosuch thing" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await screen.findByText(/Unknown slash command/);
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
});

it("opens the model control for a bare /model and changes nothing until a choice", async () => {
  const option = { id: "model", name: "Model", currentValue: "one", changeBehavior: "live", choices: [{ value: "one", name: "First model" }, { value: "two", name: "Second model" }] };
  withCommands([{ name: "model", description: "Switch the active Codex model", inputHint: "<model>", aliases: ["m"], action: { type: "set_config_option", config_id: "model" } }], [option]);
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/model" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  // The models, and no tiers beside them: this model has no efforts.
  await screen.findByRole("option", { name: "Second model" });
  expect(screen.getByTitle("Model and reasoning effort").getAttribute("aria-expanded")).toBe("true");
  expect(screen.queryByRole("listbox", { name: "Reasoning effort" })).toBeNull();
  expect(composer().value).toBe("");
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "session.setConfigOption")).toBe(false);
});

it("toggles fast mode with a bare /fast and sets it with an argument", async () => {
  const fast = { id: "fast_mode", name: "Fast mode", currentValue: "off", changeBehavior: "live", choices: [{ value: "off", name: "Off" }, { value: "on", name: "On" }] };
  withCommands([{ name: "fast", description: "Turn Codex fast mode on or off", inputHint: "[on|off]", aliases: [], action: { type: "set_config_option", config_id: "fast_mode" } }], [fast]);
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/fast" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.setConfigOption", { sessionId: "a", configId: "fast_mode", value: "on" }));
  expect(composer().value).toBe("");
  fireEvent.change(composer(), { target: { value: "/fast off" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.setConfigOption", { sessionId: "a", configId: "fast_mode", value: "off" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
});

it("queues an Agent command typed during a turn instead of steering it in as text", async () => {
  withSkills(true, true);
  withCommands([compact]);
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/compact" } });
  fireEvent.keyDown(composer(), { key: "Escape" });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.enqueue", { sessionId: "a", prompt: "/compact" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.steer")).toBe(false);
});

it("queues what the user types while a turn the Agent began is running", async () => {
  withSkills(true, true);
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.events" && params.sessionId === "a") return { events: [
      { sessionId: "a", turnId: "active-turn", seq: 1, event: { type: "turn_started", prompt: "", attachments: [], origin: { type: "background_task", summary: "Background command completed" } } },
    ], hasMore: false, snapshotSeq: 1, compactedPrefixOmitted: false };
    return base(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  await screen.findByText("Background command completed");
  fireEvent.change(composer(), { target: { value: "what did it find?" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.enqueue", { sessionId: "a", prompt: "what did it find?" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.steer")).toBe(false);
});

it("steers into a step Codex takes toward its goal, as in Codex", async () => {
  withSkills(true, true);
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.events" && params.sessionId === "a") return { events: [
      { sessionId: "a", turnId: "active-turn", seq: 1, event: { type: "turn_started", prompt: "", attachments: [], origin: { type: "goal", objective: "Refactor the parser" } } },
    ], hasMore: false, snapshotSeq: 1, compactedPrefixOmitted: false };
    return base(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  await screen.findByText("Continued toward the goal on its own");
  expect(screen.getByText("Refactor the parser").closest(".turn-origin-note")).toBeTruthy();
  fireEvent.change(composer(), { target: { value: "keep the old API too" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.steer", { sessionId: "a", turnId: "active-turn", prompt: "keep the old API too" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.enqueue")).toBe(false);
});

/** A turn of the Agent's own running in "a": what the person sends joins it or waits for it. */
function runningTurn(origin: { type: "goal"; objective: string } | { type: "background_task"; summary: string }, extra?: (method: string, params: any) => unknown) {
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.events" && params.sessionId === "a") return { events: [
      { sessionId: "a", turnId: "active-turn", seq: 1, event: { type: "turn_started", prompt: "", attachments: [], origin } },
    ], hasMore: false, snapshotSeq: 1, compactedPrefixOmitted: false };
    const answered = extra?.(method, params);
    if (answered !== undefined) return answered;
    return base(method, params);
  });
}

const picture = { type: "image", name: "shot.png", media_type: "image/png", data_base64: btoa("png") };

it("takes a picture into a running turn with the words that go with it", async () => {
  withSkills(true, true);
  runningTurn({ type: "goal", objective: "Refactor the parser" });
  const { container } = render(<App />); await connect(); await openSaved("a");
  await screen.findByText("Continued toward the goal on its own");
  // The paperclip is open while the Agent works.
  expect(screen.getByRole("button", { name: "Attach files" }).hasAttribute("disabled")).toBe(false);
  fireEvent.change(container.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [new File(["png"], "shot.png", { type: "image/png" })] } });
  await screen.findByText("shot.png");
  fireEvent.change(composer(), { target: { value: "this button is wrong" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.steer", { sessionId: "a", turnId: "active-turn", prompt: "this button is wrong", attachments: [picture] }));
  await waitFor(() => expect(screen.queryByText("shot.png")).toBeNull());
  expect(composer().value).toBe("");
});

// Grok Build 1.0.62 takes a picture only as an attached file: the session's
// imageInputSupported is false while it still accepts the file.
it("says a picture goes as a file where this version of the Agent does not see pictures", async () => {
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    const result = await original(method, params);
    return method === "session.open" ? { ...result, snapshot: { ...result.snapshot, acceptsImagePrompts: true, imageInputSupported: false } } : result;
  });
  const { container } = render(<App />); await connect(); await openSaved("a");
  expect(screen.getByRole("button", { name: "Attach files" }).getAttribute("title")).toContain("does not see pictures");
  fireEvent.change(container.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [new File(["png"], "shot.png", { type: "image/png" })] } });
  await screen.findByText("shot.png");
  expect(screen.getByText("as a file")).toBeTruthy();
});

it("queues a picture sent alone while a turn the Agent began runs, and shows it waiting", async () => {
  withSkills(true, true);
  runningTurn({ type: "background_task", summary: "Background command completed" }, (method, params) => method === "turn.enqueue"
    ? { queued: [{ id: "q1", prompt: params.prompt, queuedAtUnixMs: 1, attachments: [{ id: "h1", summary: { name: "shot.png", mediaType: "image/png", sizeBytes: 3 } }] }] }
    : undefined);
  const { container } = render(<App />); await connect(); await openSaved("a");
  await screen.findByText("Background command completed");
  fireEvent.change(container.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [new File(["png"], "shot.png", { type: "image/png" })] } });
  await screen.findByText("shot.png");
  // While it runs, Queue takes pictures alone as well as words.
  fireEvent.click(screen.getByRole("button", { name: "Queue" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.enqueue", { sessionId: "a", prompt: "", attachments: [picture] }));
  const waiting = await waitFor(() => container.querySelector(".composer-queue-item")!);
  expect(waiting.textContent).toContain("shot.png");
  expect(waiting.querySelector(".composer-queue-attachments")?.textContent).toBe("1");
});

it("keeps the words and the picture when the Agent refuses them in its running turn", async () => {
  withSkills(true, true);
  runningTurn({ type: "goal", objective: "Refactor the parser" }, (method) => method === "turn.steer" ? Promise.reject(new Error("This Agent takes words alone into a running turn")) : undefined);
  const { container } = render(<App />); await connect(); await openSaved("a");
  await screen.findByText("Continued toward the goal on its own");
  fireEvent.change(container.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [new File(["png"], "shot.png", { type: "image/png" })] } });
  await screen.findByText("shot.png");
  fireEvent.change(composer(), { target: { value: "look at this" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.steer", expect.objectContaining({ attachments: [picture] })));
  await screen.findByText("This Agent takes words alone into a running turn");
  expect(composer().value).toBe("look at this");
  expect(screen.getByText("shot.png")).toBeTruthy();
});

it("shows the picture a follow-up took into the turn beside its words", async () => {
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.events" && params.sessionId === "a") return { events: [
      { sessionId: "a", turnId: "t", seq: 1, event: { type: "turn_started", prompt: "Fix the header", attachments: [] } },
      { sessionId: "a", turnId: "t", seq: 2, event: { type: "turn_steered", prompt: "this one", attachments: [{ name: "header.png", mediaType: "image/png", sizeBytes: 3 }] } },
    ], hasMore: false, snapshotSeq: 2, compactedPrefixOmitted: false };
    return base(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  const steered = (await screen.findByText("this one")).closest(".steered-message")!;
  expect(steered.textContent).toContain("header.png");
});

it("shows an Agent's announcement above the composer until it is put away", async () => {
  try { localStorage.removeItem("synchord.dismissedAnnouncements"); } catch { /* none kept */ }
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.events" && params.sessionId === "a") return { events: [
      { sessionId: "a", seq: 1, event: { type: "announcement", id: "n1", title: "Plan mode is here", message: "Ask Grok to plan before it edits.", severity: "info", dismissible: true } },
    ], hasMore: false, snapshotSeq: 1, compactedPrefixOmitted: false };
    return base(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  await screen.findByText("Plan mode is here");
  expect(screen.getByText("Ask Grok to plan before it edits.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Dismiss: Plan mode is here" }));
  await waitFor(() => expect(screen.queryByText("Plan mode is here")).toBeNull());
  expect(JSON.parse(localStorage.getItem("synchord.dismissedAnnouncements")!)).toEqual(["n1"]);
});

it("shows the service's warning outside any turn above the composer until the next turn starts", async () => {
  try { localStorage.removeItem("synchord.dismissedAnnouncements"); } catch { /* none kept */ }
  const restored = "This conversation's saved settings were changed outside Synchord. It opened with the settings Synchord kept for it: check its permission mode before you continue.";
  const events: unknown[] = [
    { sessionId: "a", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "earlier", attachments: [] } },
    { sessionId: "a", seq: 2, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
    { sessionId: "a", seq: 3, event: { type: "notice", level: "warning", text: restored } },
    { sessionId: "a", seq: 4, event: { type: "notice", level: "info", text: "Retrying the request" } },
  ];
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.events" && params.sessionId === "a") return { events, hasMore: false, snapshotSeq: 4, compactedPrefixOmitted: false };
    return base(method, params);
  });
  const { unmount } = render(<App />); await connect(); await openSaved("a");
  await screen.findByText(restored);
  // An information notice outside a turn is not one to stop for.
  expect(screen.queryByText("Retrying the request")).toBeNull();
  expect(screen.getByRole("button", { name: `Dismiss: ${restored}` })).toBeTruthy();
  unmount();
  // Once the conversation goes on, it has been seen.
  events.push({ sessionId: "a", seq: 5, turnId: "t2", event: { type: "turn_started", prompt: "go on", attachments: [] } });
  render(<App />); await connect(); await openSaved("a");
  await screen.findByText("go on");
  expect(screen.queryByText(restored)).toBeNull();
});

it("reads the service's warning outside any turn in the reader's language", async () => {
  const { announcementsOf } = await import("./announcements");
  const { serviceMessage } = await import("./serviceText");
  const [warning] = announcementsOf([
    { sessionId: "a", seq: 3, event: { type: "notice", level: "warning", text: "This conversation's saved settings were written outside Synchord and were not used. It opened asking for approval: choose its permission mode again before you continue." } },
  ] as never);
  expect(warning).toMatchObject({ service: true, title: "", dismissible: true });
  expect(serviceMessage("zh-Hans", warning.message)).toBe("这段对话保存的设置是在 Synchord 之外写入的，未予采用，已按需要审批的方式打开。继续前请重新选择审批模式。");
});

const goalCommand = { name: "goal", description: "Give Codex a goal to keep working toward on its own, or pause, resume or clear it", inputHint: "<objective> | pause | resume | clear", aliases: [], action: { type: "manage_goal" } };

it("sets, pauses and explains the goal with /goal, never as a prompt", async () => {
  withCommands([goalCommand]);
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.setGoal") return { goal: { objective: "Ship the release notes", status: "active" } };
    return base(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  fireEvent.change(composer(), { target: { value: "/goal Ship the release notes" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.setGoal", { sessionId: "a", action: { type: "set", objective: "Ship the release notes" } }));
  expect(composer().value).toBe("");
  fireEvent.change(composer(), { target: { value: "/goal PAUSE" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.setGoal", { sessionId: "a", action: { type: "pause" } }));
  fireEvent.change(composer(), { target: { value: "/goal" } });
  fireEvent.keyDown(composer(), { key: "Escape" });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await screen.findByText("Usage: /goal <objective> | edit <objective> | pause | resume | clear");
  expect(api.call.mock.calls.filter(([method]) => method === "session.setGoal")).toHaveLength(2);
  expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue")).toBe(false);
});

it("shows the conversation's goal with the controls its state allows", async () => {
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.setGoal") return { goal: { objective: "Refactor the parser", status: "active" } };
    const result = await base(method, params);
    if (method === "session.open") return { ...result, snapshot: { ...result.snapshot, goal: { objective: "Refactor the parser", status: "active", tokensUsed: 900, timeUsedSeconds: 90 } } };
    return result;
  });
  render(<App />); await connect(); await openSaved("a");
  const bar = await screen.findByRole("region", { name: "Goal" });
  within(bar).getByText("Refactor the parser");
  // Active with nothing running: a stopped step, which Continue resumes.
  within(bar).getByText(/^Stopped\./);
  within(bar).getByText("900 tokens · 2 min");
  fireEvent.click(within(bar).getByRole("button", { name: "Continue" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.setGoal", { sessionId: "a", action: { type: "resume" } }));
  await waitFor(() => expect(within(bar).getByRole("button", { name: "Clear" }).hasAttribute("disabled")).toBe(false));
  fireEvent.click(within(bar).getByRole("button", { name: "Clear" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.setGoal", { sessionId: "a", action: { type: "clear" } }));
});

it("forks from a finished turn or with /fork and opens the new conversation", async () => {
  const recorded = [
    { sessionId: "a", turnId: "t", seq: 1, event: { type: "turn_started", prompt: "Plan the release", attachments: [] } },
    { sessionId: "a", turnId: "t", seq: 2, event: { type: "agent_message_chunk", text: "Here is a plan." } },
    { sessionId: "a", turnId: "t", seq: 3, event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
  ];
  withCommands([{ name: "fork", description: "Copy this conversation into a new one", aliases: [], action: { type: "fork_session" } }]);
  const base = api.call.getMockImplementation()!;
  let forks = 0;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.events" && params.sessionId === "a") return { events: recorded, hasMore: false, snapshotSeq: 3, compactedPrefixOmitted: false };
    if (method === "session.fork") {
      forks += 1;
      const item = { ...saved(`fork-${forks}`, "/projects/alpha"), title: "Conversation a (fork)" };
      state = { ...state, sessions: [...state.sessions, item] };
      return { session: item };
    }
    return base(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  fireEvent.click(await screen.findByRole("button", { name: "Fork from here" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.fork", { sessionId: "a", turnId: "t" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.open", { sessionId: "fork-1", allowReplacement: false, deferStart: true }));
  await screen.findByText("Opened the fork. The original conversation is unchanged.");
  // From the menu, /fork copies everything so far.
  await waitFor(() => expect(composer().disabled).toBe(false));
  fireEvent.change(composer(), { target: { value: "/fork" } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.fork", { sessionId: "fork-1" }));
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
});

it.each([false, true])("runs a command from Tools & extensions without changing the composer draft (failure: %s)", async (failed) => {
  turnFailure = failed;
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "agent.extensions") return { agent: "codex", workspacePath: "/projects/alpha", sections: [], browserBridge: true };
    const result = await original(method, params);
    if (method === "session.open") return { ...result, snapshot: { ...result.snapshot, commands: [
      { name: "usage", description: "Read usage", aliases: [], action: { type: "show_usage" } },
    ] } };
    return result;
  });
  render(<App />);
  await connect();
  await openSaved("a");
  fireEvent.change(composer(), { target: { value: "Keep my unfinished request" } });
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Tools & extensions" }));
  fireEvent.change(await screen.findByRole("combobox", { name: "Command" }), { target: { value: "usage" } });
  fireEvent.click(screen.getByRole("button", { name: "Run command" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", { sessionId: "a", prompt: "/usage", attachments: [] }));
  if (failed) await screen.findByText("Send failed");
  else await screen.findByText("/usage");
  expect(composer().value).toBe("Keep my unfinished request");
  expect(api.call.mock.calls.filter(([method]) => method === "turn.start")).toHaveLength(1);
  expect(screen.queryByRole("dialog", { name: "Tools & extensions" })).toBeNull();
});

it("applies a Tools & extensions configuration command through the existing setter while keeping the draft", async () => {
  const option = { id: "model", name: "Model", currentValue: "one", changeBehavior: "live", choices: [{ value: "two", name: "Second model" }] };
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "agent.extensions") return { agent: "codex", workspacePath: "/projects/alpha", sections: [], browserBridge: true };
    if (method === "session.setConfigOption") return { configOptions: [{ ...option, currentValue: "two" }] };
    const result = await original(method, params);
    if (method === "session.open") return { ...result, snapshot: { ...result.snapshot, configOptions: [option], commands: [
      { name: "model", description: "Change model", inputHint: "<model>", aliases: [], action: { type: "set_config_option", config_id: "model" } },
    ] } };
    return result;
  });
  render(<App />);
  await connect();
  await openSaved("a");
  fireEvent.change(composer(), { target: { value: "Keep this draft too" } });
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Tools & extensions" }));
  fireEvent.change(await screen.findByRole("combobox", { name: "Command" }), { target: { value: "model" } });
  fireEvent.change(screen.getByRole("combobox", { name: "Model" }), { target: { value: "two" } });
  fireEvent.click(screen.getByRole("button", { name: "Run command" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.setConfigOption", { sessionId: "a", configId: "model", value: "two" }));
  expect(composer().value).toBe("Keep this draft too");
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
});

// A-009: the answer to a change made in one conversation arrives after
// another is shown; it is the first conversation's, not the one on screen.
it("keeps a configuration answer with the conversation it was made in", async () => {
  const model = (current: string, choices: string[]) => ({ id: "model", name: "Model", category: "model", currentValue: current, changeBehavior: "live", choices: choices.map((value) => ({ value, name: `${value} model` })) });
  let answer!: (value: unknown) => void;
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "agent.extensions") return { agent: "codex", workspacePath: "/projects/alpha", sections: [], browserBridge: true };
    if (method === "session.setConfigOption") return new Promise((resolve) => { answer = resolve; });
    const result = await original(method, params);
    if (method === "session.open") {
      const own = params.sessionId === "a" ? model("first", ["first", "second"]) : model("third", ["third"]);
      return { ...result, snapshot: { ...result.snapshot, configOptions: [own], commands: [
        { name: "model", description: "Change model", inputHint: "<model>", aliases: [], action: { type: "set_config_option", config_id: "model" } },
      ] } };
    }
    return result;
  });
  render(<App />);
  await connect();
  await openSaved("a");
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Tools & extensions" }));
  fireEvent.change(await screen.findByRole("combobox", { name: "Command" }), { target: { value: "model" } });
  fireEvent.change(screen.getByRole("combobox", { name: "Model" }), { target: { value: "second" } });
  fireEvent.click(screen.getByRole("button", { name: "Run command" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.setConfigOption", { sessionId: "a", configId: "model", value: "second" }));
  await openSaved("b");
  expect(screen.getAllByText(/third model/).length).toBeGreaterThan(0);
  await act(async () => { answer({ configOptions: [model("second", ["first", "second"])] }); });
  expect(screen.queryByText(/second model/)).toBeNull();
  expect(screen.getAllByText(/third model/).length).toBeGreaterThan(0);
});

function sharedAgentFixture() {
  state.sessions[1] = { ...state.sessions[1], workspacePath: "/projects/alpha", workspaceRoot: "a", agent: "claude" };
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "agent.list") return { agents: [agent, { ...agent, id: "claude", name: "Claude Code" }] };
    const result = await original(method, params);
    if (method === "session.open") return { ...result, snapshot: { ...result.snapshot, configOptions: [{
      id: "permission_mode", name: "Permission mode", category: "mode", changeBehavior: "live",
      currentValue: result.agent.id === "claude" ? "bypassPermissions" : "agent-full-access",
      choices: [{ value: result.agent.id === "claude" ? "bypassPermissions" : "agent-full-access", name: "Full access" }],
    }] } };
    return result;
  });
}

it("creates a second Agent in the same workspace and sends its first message exactly once", async () => {
  sharedAgentFixture();
  render(<StrictMode><App /></StrictMode>);
  await connect();
  await openSaved("a");
  fireEvent.click(screen.getByRole("button", { name: /New session\s*Ctrl\+N/ }));
  fireEvent.click(screen.getByRole("button", { name: "Codex" }));
  fireEvent.click(screen.getByRole("option", { name: "Claude Code" }));
  fireEvent.change(composer(), { target: { value: "Review the shared files" } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", { sessionId: "created", prompt: "Review the shared files", attachments: [] }));
  expect(api.call.mock.calls.filter(([method]) => method === "session.create")).toHaveLength(1);
  expect(api.call.mock.calls.filter(([method]) => method === "turn.start")).toHaveLength(1);
  expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "claude", workspacePath: "/projects/alpha" }));
  expect(screen.queryByText(/Acknowledge.*shared.workspace/i)).toBeNull();
  expect(screen.queryByRole("button", { name: /Acknowledge|Got it/ })).toBeNull();
  expect(api.call.mock.calls.some(([method]) => method === "session.close")).toBe(false);
});

it("keeps mode and sharing information without reintroducing confirmations when changing Agents", async () => {
  sharedAgentFixture();
  render(<App />);
  await connect();
  await openSaved("a");
  for (const id of ["b", "a", "b"]) {
    await openSaved(id);
    expect(screen.getByRole("button", { name: /Full access/ })).toBeTruthy();
    expect(screen.getByText("Shared workspace · shared files")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Acknowledge|Got it/ })).toBeNull();
    expect(screen.queryByText("This session is running with the approval boundary switched off.")).toBeNull();
    expect(screen.queryByText("Plan allowance")).toBeNull();
    fireEvent.change(composer(), { target: { value: `Draft for ${id}` } });
    expect((screen.getByRole("button", { name: "Send prompt" }) as HTMLButtonElement).disabled).toBe(false);
  }
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", { sessionId: "b", prompt: "Draft for b", attachments: [] }));
  expect(api.call.mock.calls.some(([method]) => method === "session.quota" || method === "agent.health")).toBe(false);
  expect(api.call.mock.calls.some(([method]) => method === "session.setConfigOption")).toBe(false);
});

/**
 * The vendors' web apps were a second window that hid this one. They
 * are tabs in the panel now, beside the conversation, which keeps its
 * draft and its Agent.
 */
it("opens a vendor's web app as a panel tab from a new tab, beside the conversation", async () => {
  localStorage.setItem("synchord.desktop.bookmarks.v1", JSON.stringify({ schemaVersion: 1, bookmarks: [{ id: "chatgpt", title: "ChatGPT", url: "https://chatgpt.com/" }] }));
  const { container } = render(<App />);
  await connect();
  await openSaved("a");
  fireEvent.change(composer(), { target: { value: "keep this coding draft" } });
  expect(screen.queryByRole("button", { name: "Switch workspace mode" })).toBeNull();
  fireEvent.keyDown(container.querySelector(".workbench-shell")!, { key: "B", ctrlKey: true, shiftKey: true });
  const page = await screen.findByRole("region", { name: "New tab" });
  // What a bookmark's page may do is said where one is added.
  expect(within(page).queryByText(/No Agent can see or use these pages/)).toBeNull();
  fireEvent.click(within(page).getByRole("button", { name: "Add a bookmark" }));
  expect(within(page).getByText(/No Agent can see or use these pages/)).toBeTruthy();
  fireEvent.click(within(page).getByRole("button", { name: "Cancel" }));
  fireEvent.click(within(page).getByRole("button", { name: /^ChatGPT/ }));
  expect(screen.getByRole("tab", { name: "ChatGPT", selected: true })).toBeTruthy();
  expect(screen.getByRole("region", { name: "ChatGPT" })).toBeTruthy();
  expect(composer().value).toBe("keep this coding draft");
  expect(api.disconnect).not.toHaveBeenCalled();
  expect(api.call.mock.calls.some(([method]) => method === "session.close" || method === "turn.cancel" || method === "turn.start")).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Close ChatGPT" }));
  expect(screen.queryByRole("tab", { name: "ChatGPT" })).toBeNull();
});

describe("production conversation workbench", () => {
  it("connects once on cold start with the saved settings, including in StrictMode", async () => {
    render(<StrictMode><App /></StrictMode>);
    await screen.findByRole("button", { name: "Open without a message" });
    expect(api.connect).toHaveBeenCalledTimes(1);
    expect(api.connect).toHaveBeenCalledWith({ distro: undefined, agentdPath: DEFAULT_DESKTOP_SETTINGS.agentdPath });
  });

  // The start page's quiet centre: its mark and
  // question, not its greeting, and which Agent and project this one is.
  it("draws a blank conversation's centre as the start page's, with its Agent and project", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Open without a message" }));
    const centre = await waitFor(() => {
      const found = document.querySelector<HTMLElement>(".conversation-empty");
      expect(found).toBeTruthy();
      return found!;
    });
    expect(centre.querySelector("img.conversation-empty-mark")).toBeTruthy();
    expect(within(centre).getByRole("heading", { level: 2 }).textContent).toBe("What should we work on today?");
    const folder = String(api.call.mock.calls.find(([method]) => method === "session.create")![1].workspacePath);
    await waitFor(() => expect(centre.querySelector("p")?.textContent).toBe(`Codex · ${folder.split("/").pop()}`));
    expect(centre.textContent).not.toMatch(/Good (morning|afternoon|evening)|What should the agent work on/);
  });

  it("connects with the current settings even when another host was remembered", async () => {
    // The retired record an older build left behind is ignored, then cleared.
    localStorage.setItem("synchord.last-connected-host.v1", JSON.stringify({ distro: "Another distro", agentdPath: "another-agentd" }));
    render(<App />);
    await screen.findByRole("button", { name: "Open without a message" });
    expect(api.connect).toHaveBeenCalledTimes(1);
    expect(api.connect).toHaveBeenCalledWith({ distro: undefined, agentdPath: DEFAULT_DESKTOP_SETTINGS.agentdPath });
  });

  it("preserves an explicit custom service path and distro on cold start", async () => {
    localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...DEFAULT_DESKTOP_SETTINGS, distro: "Ubuntu", agentdPath: "/custom/agentd" }));
    render(<App />);
    await screen.findByRole("button", { name: "Open without a message" });
    expect(api.connect).toHaveBeenCalledWith({ distro: "Ubuntu", agentdPath: "/custom/agentd" });
  });

  it("reports a failed opening connection once without retrying or starting a model turn", async () => {
    api.connect.mockRejectedValueOnce(new Error("wsl.exe was not found"));
    render(<App />);
    await screen.findByText("wsl.exe was not found");
    expect(api.connect).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Connect" })).toBeTruthy();
    expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "session.create")).toBe(false);
  });

  it("ignores a manual Connect while the opening attempt is in flight", async () => {
    let release!: (value: unknown) => void;
    api.connect.mockImplementationOnce(() => new Promise((resolve) => { release = resolve; }));
    render(<App />);
    const connecting = await screen.findAllByRole("button", { name: "Connecting…" });
    expect(api.connect).toHaveBeenCalledTimes(1);
    for (const button of connecting) fireEvent.click(button);
    await act(async () => { release({ protocolVersion: 1 }); });
    await screen.findByRole("button", { name: "Open without a message" });
    expect(api.connect).toHaveBeenCalledTimes(1);
  });

  it("leaves a manual Disconnect effective for the rest of the run", async () => {
    render(<App />);
    await screen.findByRole("button", { name: "Open without a message" });
    // Disconnecting is in Settings, Environment, since the corner went quiet.
    fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /^Settings/ }));
    fireEvent.click(await screen.findByRole("tab", { name: "Environment" }));
    fireEvent.click(screen.getByRole("button", { name: "Disconnect" }));
    await waitFor(() => expect(api.disconnect).toHaveBeenCalledTimes(1));
    expect(screen.getByRole("button", { name: "Connect" })).toBeTruthy();
    expect(api.connect).toHaveBeenCalledTimes(1);
  });

  it("stays disconnected after a desktop-data import until the user connects manually", async () => {
    localStorage.setItem(MIGRATION_RECONNECT_PAUSED, "true");
    render(<App />);
    expect(screen.getByRole("button", { name: "Connect" })).toBeTruthy();
    expect(api.connect).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByRole("button", { name: "Open without a message" });
    expect(api.connect).toHaveBeenCalledTimes(1);
    expect(localStorage.getItem(MIGRATION_RECONNECT_PAUSED)).toBeNull();
  });

  it("reports an interrupted desktop-data import instead of connecting over it", async () => {
    localStorage.setItem(MIGRATION_IN_PROGRESS, JSON.stringify({ startedAt: "2026-09-22T00:00:00Z", source: "Test profile" }));
    render(<App />);
    await screen.findByText(DESKTOP_MIGRATION_COPY.en.interrupted);
    expect(api.connect).not.toHaveBeenCalled();
    expect(localStorage.getItem(MIGRATION_IN_PROGRESS)).not.toBeNull();
    expect(screen.getByRole("button", { name: "Connect" })).toBeTruthy();
  });

  it("honors the new-line shortcut and does not submit an IME confirmation on the new surface", async () => {
    render(<App />);
    await connect();
    fireEvent.change(composer(), { target: { value: "firstsecond" } });
    composer().setSelectionRange(5, 5);
    fireEvent.keyDown(composer(), { key: "Enter", ctrlKey: true });
    expect(composer().value).toBe("first\nsecond");
    fireEvent.keyDown(composer(), { key: "Enter", isComposing: true });
    expect(api.call.mock.calls.filter(([method]) => method === "session.create")).toHaveLength(0);
  });

  it("keeps an offline draft and creates/sends only once to the returned native session", async () => {
    render(<StrictMode><App /></StrictMode>);
    fireEvent.change(composer(), { target: { value: "Implement the change" } });
    await connect();
    expect(composer().value).toBe("Implement the change");
    let release!: () => void;
    holdCreation = () => new Promise<void>((resolve) => { release = resolve; });
    const send = screen.getByRole("button", { name: "Send prompt" });
    fireEvent.click(send);
    fireEvent.click(send);
    await waitFor(() => expect(api.call.mock.calls.filter(([method]) => method === "session.create")).toHaveLength(1));
    release();
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", { sessionId: "created", prompt: "Implement the change", attachments: [] }));
    expect(api.call.mock.calls.filter(([method]) => method === "turn.start")).toHaveLength(1);
    // Its first words name it for now, said to be derived: a rename would be
    // the person's own title and keep every automatic one out.
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.update", { sessionId: "created", title: "Implement the change", titleSource: "derived" }));
  });

  it("retains the draft on setup failure and returns a failed first send to its created conversation", async () => {
    render(<App />);
    await connect();
    fireEvent.change(composer(), { target: { value: "Keep these instructions" } });
    creationFailure = true;
    fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
    await screen.findByText("Session setup failed");
    expect(composer().value).toBe("Keep these instructions");
    expect(api.call.mock.calls.filter(([method]) => method === "turn.start")).toHaveLength(0);
    creationFailure = false;
    turnFailure = true;
    fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
    await screen.findByText("Send failed");
    expect(composer().value).toBe("Keep these instructions");
    expect(screen.queryByRole("region", { name: "New session" })).toBeNull();
  });

  // Muse Code on Windows refuses a trusted WSL folder: said
  // plainly where the start failed and where a reopened one failed, the
  // vendor's own words kept beside it.
  const museRefusal = "remote RPC error -32603: failed to create agent session: remote RPC error -32603: internal error: compose session runtime: resolve serve project trust: failed to resolve project root for trust at \\\\wsl.localhost\\Ubuntu\\home\\person\\projects\\Synchord: workspace trust target is unavailable or changed";
  it("says plainly why Muse Code refused a WSL folder when the start failed", async () => {
    holdCreation = async () => { throw new Error(museRefusal); };
    render(<App />);
    await connect();
    fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
    await screen.findByText("Muse Code on Windows can't trust a WSL folder");
    expect(screen.getByText(/add this project on WSL and use Muse Code there/)).toBeTruthy();
    expect(screen.getByText(museRefusal)).toBeTruthy();
  });

  it("says plainly why Muse Code refused a WSL folder when a reopened one started", async () => {
    // Read from its record; typing starts its Agent, which refuses.
    const original = api.call.getMockImplementation()!;
    api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
      if (method === "session.open" && params.deferStart) return { ...(await original(method, params)), dormant: true };
      if (method === "session.open") throw new Error(museRefusal);
      return original(method, params);
    });
    render(<App />);
    await connect();
    await openSaved("a");
    fireEvent.change(composer(), { target: { value: "Go on" } });
    await waitFor(() => expect(document.querySelector(".error-toast")?.textContent).toContain("Muse Code on Windows can't trust a WSL folder. Full access has Muse Code trust the project folder"));
    expect(document.querySelector(".error-toast")?.textContent).not.toContain("workspace trust target");
  });

  it("sends an image in a native conversation whose Agent takes images", async () => {
    const { container } = render(<App />);
    await connect();
    await openSaved("a");
    const files = container.querySelector<HTMLInputElement>('input[type="file"]')!;
    fireEvent.change(files, { target: { files: [new File(["png"], "shot.png", { type: "image/png" })] } });
    await screen.findByText("shot.png");
    fireEvent.change(composer(), { target: { value: "What is this?" } });
    fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({
      sessionId: "a", prompt: "What is this?",
      attachments: [{ type: "image", name: "shot.png", media_type: "image/png", data_base64: btoa("png") }],
    })));
  });

  it("keeps drafts with their saved conversation and a separate unsent new conversation", async () => {
    render(<App />);
    await connect();
    await openSaved("a");
    expect(screen.getByRole("button", { name: "Attach files" }).getAttribute("title")).toBe("Attach images or bounded text/code files");
    fireEvent.change(composer(), { target: { value: "Only for alpha" } });
    fireEvent.click(screen.getByRole("button", { name: /New session\s*Ctrl\+N/ }));
    fireEvent.change(composer(), { target: { value: "A separate new task" } });
    await openSaved("b");
    expect(composer().value).toBe("");
    fireEvent.change(composer(), { target: { value: "Only for beta" } });
    await openSaved("a");
    await waitFor(() => expect(composer().value).toBe("Only for alpha"));
    fireEvent.click(screen.getByRole("button", { name: /New session\s*Ctrl\+N/ }));
    expect(composer().value).toBe("A separate new task");
    expect(api.call.mock.calls.filter(([method]) => method === "turn.start")).toHaveLength(0);
  });

  it("refreshes the catalog while an existing conversation remains live", async () => {
    render(<App />);
    await connect();
    await openSaved("a");
    fireEvent.click(screen.getByRole("button", { name: /New session\s*Ctrl\+N/ }));
    openStartModels();
    const listsBefore = api.call.mock.calls.filter(([method]) => method === "agent.list").length;
    fireEvent.click(screen.getByRole("button", { name: "Refresh models" }));
    await waitFor(() => expect(api.call.mock.calls.filter(([method]) => method === "agent.list")).toHaveLength(listsBefore + 1));
    expect(api.disconnect).not.toHaveBeenCalled();
    expect(api.call.mock.calls.filter(([method]) => method === "session.close")).toHaveLength(0);
  });

  it("restores a failed send to its original conversation after navigation", async () => {
    render(<App />);
    await connect();
    await openSaved("a");
    let fail!: (reason: Error) => void;
    holdTurn = () => new Promise<void>((_, reject) => { fail = reject; });
    fireEvent.change(composer(), { target: { value: "Unsent alpha request" } });
    fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", { sessionId: "a", prompt: "Unsent alpha request", attachments: [] }));
    await openSaved("b");
    fireEvent.change(composer(), { target: { value: "Beta draft" } });
    fail(new Error("Late alpha failure"));
    await screen.findByText("Late alpha failure");
    expect(composer().value).toBe("Beta draft");
    await openSaved("a");
    expect(composer().value).toBe("Unsent alpha request");
  });
});

it("uses the selected model and the tier chosen beside it when creating a conversation", async () => {
  render(<App />);
  await connect();
  // One menu for both: the models, then the effort's row with its tiers beside it.
  fireEvent.click(screen.getByTitle("Model and reasoning effort"));
  fireEvent.click(screen.getByRole("option", { name: "catalog-model" }));
  expect(document.querySelector(".new-conversation .composer-config-model")?.textContent).toBe("catalog-model");
  fireEvent.click(screen.getByTitle("Model and reasoning effort"));
  fireEvent.mouseEnter(screen.getByRole("button", { name: /^Reasoning effort/ }));
  fireEvent.click(within(screen.getByRole("listbox", { name: "Reasoning effort" })).getByRole("option", { name: /^high/ }));
  expect(document.querySelector(".new-conversation .composer-config-effort")?.textContent).toBe("high");
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ model: "catalog-model", reasoningEffort: "high" })));
  expect(api.call.mock.calls.filter(([method]) => method === "turn.start")).toHaveLength(0);
});

/**
 * Opening a conversation turned the start page to its
 * Agent but left the model, effort and route of the Agent before, and an
 * Antigravity conversation started from there failed on Codex's route. The
 * Agent comes with its own route and the choice its last new conversation
 * began with.
 */
it("starts the Agent of a conversation just opened on that Agent's own route and last choice", async () => {
  const route = (id: string, models: string[]) => ({ id, name: id, available: true, preferred: true, capabilities: ["model_selection", "reasoning_effort"], models, reasoningEfforts: ["low", "high"], description: "" });
  const codex = { ...agent, transports: [route("native", agent.models)] } as AgentDescriptor;
  // Antigravity names its efforts per model, as its desktop server reports them.
  const antigravity = { id: "antigravity", name: "Antigravity", available: true, capabilities: ["model_selection", "reasoning_effort"], models: ["Gemini Flash (High)"], reasoningEfforts: ["low", "high"],
    transports: [{ ...route("antigravity_server", ["Gemini Flash (High)"]), modelReasoningEfforts: [{ model: "Gemini Flash (High)", efforts: ["low", "high"] }] }] } as AgentDescriptor;
  state = { ...state, sessions: [...state.sessions, { ...saved("g", "/projects/beta"), agent: "antigravity", transport: "antigravity_server" }] };
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "agent.list") return { agents: [codex, antigravity] };
    if (method === "session.open" && params.sessionId === "g") return { ...opened(state.sessions.find((item) => item.sessionId === "g")!), agent: { id: "antigravity", name: "Antigravity", version: "test", protocolVersion: 1 } };
    return original(method, params);
  });
  localStorage.setItem("synchord.launch.choices.v1", JSON.stringify({ antigravity: { model: "Gemini Flash (High)", reasoningEffort: "high" } }));
  render(<App />);
  await connect();
  // Codex on the start page, on a model of its own.
  openStartModels();
  fireEvent.click(screen.getByRole("option", { name: "catalog-model" }));
  await openSaved("g");
  fireEvent.click(screen.getByRole("button", { name: /New session\s*Ctrl\+N/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "antigravity", transport: "antigravity_server", model: "Gemini Flash (High)", reasoningEffort: "high" })));
  // And the next one remembers what this one began with.
  expect(JSON.parse(localStorage.getItem("synchord.launch.choices.v1")!).antigravity).toEqual({ model: "Gemini Flash (High)", reasoningEffort: "high" });
});

it("reads the reviews at connection, links the two conversations and returns findings into the implementer", async () => {
  const ready = {
    reviewId: "r1", implementerSessionId: "a", implementerAgent: "codex", reviewerSessionId: "b", reviewerAgent: "codex", workspacePath: "/projects/alpha", createdAtUnixMs: 5,
    rounds: [{ round: 1, status: "findings_ready", brief: "Check cancellation.", requestedAtUnixMs: 5, requestTurnId: "review-turn",
      evidence: { revision: { repository: true, branch: "main", head: "0123456789abcdef", tree: "tree-a", workspaceTree: "tree-a" }, base: "0123456789abcdef", files: [], filesOmitted: 0, diffBytes: 0, diffOmittedBytes: 0, checks: [], turns: 1 } }],
  };
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "review.list") return { reviews: [ready] };
    if (method === "review.return") return { review: { ...ready, rounds: [{ ...ready.rounds[0], status: "returned", returnedTurnId: "back", returnedAtUnixMs: 9 }] } };
    return base(method, params);
  });
  render(<App />);
  await connect();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("review.list", {}));
  // The reviewer's row names the work it reviews.
  expect(screen.getByRole("button", { name: /Conversation b.*reviews Conversation a/ })).toBeTruthy();
  await openSaved("a");
  fireEvent.click(screen.getByRole("button", { name: "Codex · Findings ready" }));
  expect(screen.getByText("Reviews of this work")).toBeTruthy();
  fireEvent.change(screen.getByLabelText("Note for the implementer (optional)"), { target: { value: "Start with the first finding." } });
  fireEvent.click(screen.getByRole("button", { name: "Return to “Conversation a”" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("review.return", { reviewId: "r1", round: 1, note: "Start with the first finding." }));
  expect(await screen.findByText("Findings returned to “Conversation a”.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Codex · Returned" })).toBeTruthy();
  // The service begins the turn; the desktop sends nothing itself.
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
});

it("copies recorded tools and asks another conversation to review what the dialog shows", async () => {
  const recorded = [
    { sessionId: "a", turnId: "t", seq: 1, event: { type: "turn_started", prompt: "Inspect cancellation", attachments: [] } },
    { sessionId: "a", turnId: "t", seq: 2, event: { type: "tool_call", tool_call_id: "check", title: "run tests", status: "failed", kind: "execute", detail: { type: "command", command: "npm test", output: { text: "cancellation assertion failed" }, exit_code: 1 } } },
    { sessionId: "a", turnId: "t", seq: 3, event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
  ];
  const evidence = {
    revision: { repository: true, branch: "main", head: "0123456789abcdef", tree: "tree-a", workspaceTree: "tree-a" }, base: "0123456789abcdef",
    files: [{ path: "src/cancel.ts", status: "M", added: 3, removed: 1 }], filesOmitted: 0, diffBytes: 90, diffOmittedBytes: 0,
    checks: [{ command: "npm test", outcome: "failed", exitCode: 1 }], turns: 1,
  };
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method, params) => {
    if (method === "session.events" && params.sessionId === "a") return { events: recorded, hasMore: false, snapshotSeq: 3, compactedPrefixOmitted: false };
    // The export is the service's (session.export), its secrets taken out.
    if (method === "session.export" && params.sessionId === "a") return { kind: "text", markdown: "## Turn 1\n\n`npm test` failed: cancellation assertion failed (exit code 1)\n", historyComplete: true };
    if (method === "review.prepare") return { evidence, evidenceText: "---\nSynchord review request · round 1\n" };
    if (method === "review.request") {
      return { review: { reviewId: "r1", implementerSessionId: "a", implementerAgent: "codex", reviewerSessionId: "b", reviewerAgent: "codex", workspacePath: "/projects/alpha", createdAtUnixMs: 5,
        rounds: [{ round: 1, status: "reviewing", brief: params.brief, evidence, requestedAtUnixMs: 5, requestTurnId: "review-turn" }] } };
    }
    return base(method, params);
  });
  const writeText = vi.fn().mockResolvedValue(undefined);
  const original = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  try {
    render(<App />);
    await connect();
    await openSaved("a");
    fireEvent.change(composer(), { target: { value: "Keep the source draft" } });
    fireEvent.click(screen.getByRole("button", { name: "Session actions for Conversation a" }));
    fireEvent.click(screen.getByRole("button", { name: "Copy export" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledOnce());
    expect(api.call).toHaveBeenCalledWith("session.export", { sessionId: "a" });
    expect(writeText).toHaveBeenCalledWith("## Turn 1\n\n`npm test` failed: cancellation assertion failed (exit code 1)\n");
    // From the Collaborate menu: the header's own Review button is gone.
    expect(screen.queryByRole("button", { name: "Review" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /^Collaborate/ }));
    const collaborate = await screen.findByRole("dialog", { name: "Collaborate" });
    fireEvent.click(within(collaborate).getByRole("button", { name: /^Review/ }));
    fireEvent.click(within(collaborate).getByRole("radio", { name: /This conversation's changes/ }));
    fireEvent.click(within(collaborate).getByRole("button", { name: "Choose a reviewer…" }));
    // The evidence is read and shown before anything is sent.
    await screen.findByText("1 failed");
    expect(api.call).toHaveBeenCalledWith("review.prepare", { sessionId: "a" });
    expect(screen.getByText("1 file changed · +3 −1")).toBeTruthy();
    expect(api.call.mock.calls.some(([method]) => method === "review.request" || method === "turn.start")).toBe(false);
    fireEvent.click(screen.getByRole("radio", { name: "Existing conversation" }));
    fireEvent.change(screen.getByRole("combobox", { name: "Existing conversation" }), { target: { value: "b" } });
    fireEvent.change(screen.getByLabelText("Brief"), { target: { value: "Review cancellation first." } });
    fireEvent.click(screen.getByRole("button", { name: "Send for review" }));
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("review.request", { sessionId: "a", reviewer: { type: "existing", sessionId: "b" }, brief: "Review cancellation first.", expectedWorkspaceTree: "tree-a" }));
    // Opened from its record, the reviewer's Agent starts first; the
    // service sends the request, not the composer.
    expect(api.call).toHaveBeenCalledWith("session.open", { sessionId: "b", allowReplacement: false });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
    expect(screen.getByText("Review requested from Codex.")).toBeTruthy();
    // The implementer links to its review, and the Reviews view is open.
    expect(screen.getByRole("button", { name: "Codex · Reviewing" })).toBeTruthy();
    expect(screen.getByText("Reviews of this work")).toBeTruthy();
    expect(composer().value).toBe("Keep the source draft");
  } finally {
    if (original) Object.defineProperty(navigator, "clipboard", original);
    else Reflect.deleteProperty(navigator, "clipboard");
  }
});

/**
 * What the companion asks of the workbench: a line sent as the
 * composer would send it, and files put in the composer, never sent. The
 * host has already held each to what the companion showed.
 */
describe("what the companion asks of the workbench", () => {
  it("sends its line now when the conversation is idle, behind the turn at work otherwise, and nothing when switched off", async () => {
    withSkills();
    render(<App />);
    await connect(); await openSaved("a");
    act(() => api.companion!.reply({ sessionId: "a", text: "also run the linter" }));
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", { sessionId: "a", prompt: "also run the linter", attachments: [] }));
    // The composer is the person's own: the line never passed through it.
    expect(composer().value).toBe("");
    act(() => api.companion!.reply({ sessionId: "a", text: "and then the tests" }));
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.enqueue", { sessionId: "a", prompt: "and then the tests" }));
    // A command needs the composer's menus, and a conversation not open here is not live.
    api.call.mockClear();
    act(() => api.companion!.reply({ sessionId: "a", text: "/compact" }));
    act(() => api.companion!.reply({ sessionId: "b", text: "hello" }));
    localStorage.setItem("synchord.companion.behavior.v1", JSON.stringify({ actions: false }));
    act(() => api.companion!.reply({ sessionId: "a", text: "switched off" }));
    await act(async () => { await Promise.resolve(); });
    expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue")).toBe(false);
  });

  it("puts files dropped on it into the composer of the conversation in view, unsent", async () => {
    render(<App />);
    await connect(); await openSaved("a");
    act(() => api.companion!.drop({ files: [{ name: "notes.txt", type: "text/plain", lastModified: 1, bytes: new TextEncoder().encode("hello") }] }));
    await screen.findByText("notes.txt");
    expect(api.call.mock.calls.some(([method]) => method === "turn.start" || method === "turn.enqueue")).toBe(false);
  });
});

// A conversation opened from the sidebar is read from its
// record and its Agent starts when it is used; one left idle out of
// view for ten minutes gives its Agent up the same way. Its snapshot still
// lists /rewind, so Rewind shows beside each message -- and unlike every other
// dialog that needs the Agent (fork, /memories, /privacy...), it asks the
// service without starting it: agentd answers "session not found", the dialog
// reads "Could not read the checkpoint: session not found", and "Rewind to
// here" fails the same way.
it("F4: Rewind beside a message of a conversation opened from its record starts its Agent first", async () => {
  withCommands([{ name: "rewind", description: "Restore the files to before a message", aliases: [], action: { type: "rewind_files" } }]);
  const base = api.call.getMockImplementation()!;
  let live = false;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "session.events" && params.sessionId === "a") return { events: [
      { sessionId: "a", turnId: "t", seq: 1, event: { type: "turn_started", prompt: "Fix the header", attachments: [] } },
      { sessionId: "a", turnId: "t", seq: 2, event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
    ], hasMore: false, snapshotSeq: 2, compactedPrefixOmitted: false };
    // As agentd answers: read from its record until something starts its Agent.
    if (method === "session.open" && params.deferStart) return { ...(await base(method, params)), dormant: true };
    if (method === "session.open") live = true;
    if (method === "session.rewindFiles") {
      if (!live) throw new Error("session not found");
      return { canRewind: true, filesChanged: ["notes.txt"], insertions: 1, deletions: 1 };
    }
    return base(method, params);
  });
  render(<App />); await connect(); await openSaved("a");
  fireEvent.click(await screen.findByRole("button", { name: "Rewind to before this message" }));
  expect(await screen.findByText("Restores 1 file to how it was before this message:")).toBeTruthy();
  expect(screen.queryByText(/session not found/)).toBeNull();
});
