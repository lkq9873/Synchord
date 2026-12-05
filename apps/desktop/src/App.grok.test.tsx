// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { ResidentSession } from "./generated/ResidentSession";
import { agentRow, closeStartMenu, openStartSetting, startOptions, startPanel, startRow, startRowIds, startTags, startValue } from "./startMenu.test.helpers";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), listen: vi.fn(), pick: vi.fn() }));
let notify: (notification: { method: string; params: unknown }) => void = () => undefined;
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  listenAgentd: api.listen,
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  pickWorkspacePath: api.pick,
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

const grok: AgentDescriptor = { id: "grok", name: "Grok Build", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const PLAYGROUND = "/home/u/collab-playground";
// A competition member's own folder, which no project names.
const MEMBER_FOLDER = "/home/u/.local/state/synchord/run-worktrees/r1/m3";
const MEMBER = "Login rate-limit after 5 failures with tests";
const OTHER = "Grok adapter token usage reporting";

const own: ResidentSession = { id: "g-member", cwd: MEMBER_FOLDER, model: "grok-4.5", reasoningEffort: "low", activity: "idle", resident: true };
const beside: ResidentSession = { id: "g-other", title: OTHER, cwd: "/home/u/wt/grok", model: "grok-4.7", reasoningEffort: "xhigh", activity: "idle", resident: true };
const asleep: ResidentSession = { id: "g-old", title: "Grok Build 1.0.62 adapter audit", cwd: "/home/u/wt/grok", activity: "dormant" };

function saved(sessionId: string, title: string, workspacePath = PLAYGROUND): DurableSession {
  return { sessionId, workspaceRoot: workspacePath === PLAYGROUND ? "playground" : "grok-wt", workspacePath, agent: "grok", agentVersion: "1.0.62", transport: "acp",
    title, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
}

let state: GetDurableStateResponse;
let created = 0;

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  created = 0;
  state = {
    schemaVersion: 1,
    settings: { preferredAgent: "grok", hiddenBuiltinAgents: [], builtinAgentOrder: ["grok", "claude", "codex", "antigravity", "muse"] },
    projects: [{ workspaceRoot: "playground", workspacePath: PLAYGROUND, lastOpenedAtUnixMs: 2 }],
    sessions: [saved("member", MEMBER), saved("other", OTHER, "/home/u/wt/grok")],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockImplementation(async (_onRequest: unknown, onNotification: typeof notify) => { notify = onNotification; return () => undefined; });
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [grok] };
    if (method === "state.snapshot") return state;
    if (method === "session.create" || method === "session.open") {
      const sessionId = method === "session.create" ? `created-${++created}` : String(params.sessionId);
      if (method === "session.create") state = { ...state, sessions: [...state.sessions, saved(sessionId, "")] };
      return { agent: { id: "grok", name: "Grok Build", version: "1.0.62", protocolVersion: 1 }, openedExisting: method === "session.open", nativeResumed: method === "session.open",
        interruptedTurn: false, pendingApprovalsDropped: false,
        snapshot: { sessionId, workspaceRoot: "playground", workspacePath: sessionId === "member" ? MEMBER_FOLDER : PLAYGROUND, transport: "acp", runtime: "ready", seq: 0,
          configOptions: [], commands: [], turns: [], acceptsImagePrompts: false, ...(sessionId === "member" ? { residentSessions: [own, asleep] } : {}) } };
    }
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "nativeHistory.list") return { sessions: [
      { identity: { agent: "grok", transport: "acp", nativeSessionId: "g-member" }, title: MEMBER, busy: false, importedSessionId: "member" },
      { identity: { agent: "grok", transport: "acp", nativeSessionId: "g-other" }, title: OTHER, busy: false, importedSessionId: "other" },
    ] };
    if (method === "run.list") return { runs: [] };
    if (method === "review.list") return { reviews: [] };
    if (method === "schedule.list") return { tasks: [], activeRuns: [] };
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    if (method === "session.skills") return { sessionId: params.sessionId, entries: [], supportsSteering: true };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method === "workspace.listDirectory") return { entries: [] };
    if (method === "agent.health") return { agents: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "settings.update" || method === "session.focus" || method === "session.update") return params;
    return {};
  });
});
afterEach(cleanup);

// Beside Grok Build in the Agent menu, as Claude Code's agent is.
// Waited for: under a full run the start page can draw its Agent menu a moment after its buttons.
const agentMenu = async () => {
  const trigger = await waitFor(() => {
    const found = document.querySelector<HTMLElement>(".new-conversation .agent-picker-trigger");
    expect(found).toBeTruthy();
    return found!;
  });
  fireEvent.click(trigger);
};

it("sends the folder trusted for Grok Build's plugins, and its web search, with the next conversation alone", async () => {
  api.pick.mockResolvedValue("/home/u/grok-plugins/review-kit");
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  // Not under the greeting any more, nor among the approval modes.
  expect(screen.queryByRole("button", { name: "Plugin directory" })).toBeNull();
  await agentMenu();
  // Its profile, web search, plugin directory and tools, a row each.
  await waitFor(() => expect(startRowIds()).toEqual(["web_search", "plugin_dir", "tool_limits"]));
  expect(startValue("web_search")).toBe("On");
  const folders = await openStartSetting("plugin_dir", "Plugin directory");
  await act(async () => { fireEvent.click(within(folders).getByRole("option", { name: "Choose a folder…" })); });
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain("Trust the folder review-kit?");
  await act(async () => { fireEvent.click(within(dialog).getByRole("button", { name: "Trust and use" })); });
  await agentMenu();
  fireEvent.click(within(await openStartSetting("web_search", "Web search")).getByRole("option", { name: "Off" }));
  expect(startValue("web_search")).toBe("Off");
  closeStartMenu();
  // What was chosen is under the box, the Agent's button its name alone.
  expect(document.querySelector(".new-conversation .agent-picker-trigger")?.textContent).toBe("Grok Build");
  expect(startTags()).toEqual(["No web search", "review-kit"]);
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "grok", pluginDir: "/home/u/grok-plugins/review-kit", webSearch: false })));

  // The next new conversation starts without the folder.
  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(startTags()).toEqual(["No web search"]);
  await agentMenu();
  expect(within(await openStartSetting("plugin_dir", "Plugin directory")).getByRole("option", { name: "None" }).getAttribute("aria-selected")).toBe("true");
  closeStartMenu();
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(created).toBe(2));
  const second = api.call.mock.calls.filter(([method]) => method === "session.create")[1][1] as Record<string, unknown>;
  expect(second).not.toHaveProperty("pluginDir");
});

// An Agent's own choices show beside its row
// before it is chosen; choosing an Agent used to close the menu, so they
// showed only once it was opened again.
it("shows Grok Build's own choices beside its row before it is chosen, and a choice there picks it", async () => {
  state = { ...state, settings: { ...state.settings, preferredAgent: "codex" } };
  const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [codex, grok] };
    if (method === "agent.startOptions") return { options: [] };
    return base(method, params);
  });
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  await waitFor(() => expect(document.querySelector(".new-conversation .agent-picker-trigger")?.textContent).toContain("Codex"));
  await agentMenu();
  // Beside Codex only its appended prompt and tools (App.toolLimits.test.tsx), not Grok Build's search; Grok Build's row says it has more, and pointing at it opens them.
  expect(startRowIds()).toEqual(["append_prompt", "tool_limits"]);
  const grokRow = agentRow("grok")!;
  expect(grokRow.querySelector(".agent-picker-beside-hint")).toBeTruthy();
  expect(agentRow("codex")!.querySelector(".agent-picker-beside-hint")).toBeTruthy();
  fireEvent.mouseEnter(grokRow);
  await waitFor(() => expect(startRow("web_search")).not.toBeNull());
  fireEvent.click(within(await openStartSetting("web_search", "Web search")).getByRole("option", { name: "Off" }));
  // Chosen beside it: Grok Build is the Agent now, without web search; the menu stays open on its rows.
  expect(document.querySelector(".new-conversation .agent-picker-trigger")?.textContent).toBe("Grok Build");
  expect(agentRow("grok")?.getAttribute("aria-selected")).toBe("true");
  expect(startValue("web_search")).toBe("Off");
  closeStartMenu();
  expect(startTags()).toEqual(["No web search"]);
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "grok", webSearch: false })));
});

// What is beside an Agent is set in one open menu, not one choice a time.
it("keeps the menu open on Grok Build's lists after a choice beside it, its profiles there at once", async () => {
  state = { ...state, settings: { ...state.settings, preferredAgent: "codex" } };
  const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
  const profiles = { id: "agent_profile", name: "Agent profile", category: "behavior", currentValue: "", changeBehavior: "new_session",
    choices: [{ value: "", name: "Default" }, { value: "reviewer", name: "reviewer", description: "Reads and reviews" }] };
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [codex, grok] };
    if (method === "agent.startOptions") return { options: params.agent === "grok" ? [profiles] : [] };
    return base(method, params);
  });
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  await waitFor(() => expect(document.querySelector(".new-conversation .agent-picker-trigger")?.textContent).toContain("Codex"));
  await agentMenu();
  fireEvent.mouseEnter(agentRow("grok")!);
  await waitFor(() => expect(startRowIds()).toEqual(["agent_profile", "web_search", "plugin_dir", "tool_limits"]));
  // Its profiles read beside it before it is chosen.
  await waitFor(() => expect(startValue("agent_profile")).toBe("Default"));
  fireEvent.click(within(await openStartSetting("web_search", "Web search")).getByRole("option", { name: "Off" }));
  // Grok Build is chosen and its rows stay, its profiles read beside it shown at once.
  expect(startOptions()).toBeNull();
  expect(startValue("web_search")).toBe("Off");
  expect(startValue("agent_profile")).toBe("Default");
  const offered = await openStartSetting("agent_profile", "Grok Build's agent");
  expect(within(offered).getByRole("option", { name: "reviewer" }).title).toBe("reviewer\nReads and reviews");
  fireEvent.click(within(offered).getByRole("option", { name: "reviewer" }));
  expect(startValue("agent_profile")).toBe("reviewer");
  closeStartMenu();
  expect(startPanel()).toBeNull();
  expect(startTags()).toEqual(["reviewer", "No web search"]);
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "grok", webSearch: false, startChoices: { agentProfile: "reviewer" } })));
});

it("names a run member's project, not its worktree, and lists the Grok conversations live beside it", async () => {
  const { container } = render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button").find((node) => node.classList.contains("session-open") && node.textContent?.includes(MEMBER))!);
  // The folder is an icon named on hover: the project's name, then the member's own folder.
  await waitFor(() => expect(container.querySelector(".header-project")?.getAttribute("aria-label")).toBe("collab-playground"));
  expect(container.querySelector(".header-project")?.getAttribute("title")).toBe(`collab-playground\n${MEMBER_FOLDER}`);

  const header = within(container.querySelector<HTMLElement>(".workbench-header")!);
  fireEvent.click(header.getByRole("button", { name: "Show panel" }));
  fireEvent.click(screen.getByRole("button", { name: "New tab (Ctrl+Shift+B)" }));
  fireEvent.click(within(screen.getByRole("region", { name: "New tab" })).getByRole("button", { name: /^Background/ }));
  // Alone on its process, it lists nothing.
  expect(screen.queryByRole("region", { name: "Open in the same Grok process" })).toBeNull();

  // The roster changes without a turn: another conversation is now live on the process.
  await act(async () => {
    notify({ method: "session.event", params: { event: { sessionId: "member", seq: 1, turnId: null, event: { type: "resident_sessions", sessions: [beside, own, asleep] } } } });
  });
  const roster = await screen.findByRole("region", { name: "Open in the same Grok process" });
  expect(await within(roster).findByText("This one · idle")).toBeTruthy();
  expect(within(roster).getByText(/1 more of Grok's sessions is not running/)).toBeTruthy();
  fireEvent.click(within(roster).getByRole("button", { name: new RegExp(OTHER) }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.open", expect.objectContaining({ sessionId: "other" })));
});
