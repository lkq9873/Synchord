// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { SessionTeam } from "./generated/SessionTeam";
import type { TeamHead } from "./generated/TeamHead";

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

const NAMES: Record<AgentKind, string> = { codex: "Codex", claude: "Claude Code", grok: "Grok Build", muse: "Muse Code", antigravity: "Antigravity" };
const descriptor = (id: AgentKind): AgentDescriptor => ({ id, name: NAMES[id], available: true, capabilities: [], models: [], reasoningEfforts: [] });

function saved(id: string, agent: AgentKind, title: string, lead?: string): DurableSession {
  return {
    sessionId: id, workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent, agentVersion: "test", transport: agent === "muse" ? "msp" : "native",
    title, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2,
    ...(lead ? { teamLead: { leadSessionId: lead, handle: `h-${id}` } } : {}),
  };
}

function opened(item: DurableSession): CreateSessionResponse {
  return { agent: { id: item.agent, name: NAMES[item.agent], version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
    snapshot: { sessionId: item.sessionId, workspaceRoot: item.workspaceRoot, workspacePath: item.workspacePath, transport: item.transport, runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [] } };
}

function head(sessionId: string, agent: AgentKind, title: string, status: TeamHead["status"]): TeamHead {
  return { handle: `h-${sessionId}`, sessionId, agent, title, status, startedAtUnixMs: 1, live: status === "running" };
}

let state: GetDurableStateResponse;
let team: SessionTeam;
let notify: (notification: { method: string; params: unknown }) => void;

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  state = {
    schemaVersion: 1,
    settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved("a", "codex", "Conversation a"), saved("h", "muse", "Parser", "a")],
  };
  team = { leadSessionId: "a", settings: { enabled: false, members: [], minutesPerHead: 30, worktrees: false }, leadRoute: "tool", heads: [] };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true, teamLeads: ["claude", "codex", "grok", "muse", "antigravity"] } });
  api.listen.mockImplementation(async (_onRequest: unknown, onNotification: typeof notify) => {
    notify = onNotification;
    return () => undefined;
  });
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: (["codex", "claude", "muse"] as const).map(descriptor) };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened(state.sessions.find((item) => item.sessionId === params.sessionId)!);
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "team.get") return { team };
    if (method === "team.configure") {
      team = { ...team, settings: params.settings as SessionTeam["settings"] };
      return { team };
    }
    if (method === "team.stop") return { stopped: 1, team };
    if (method === "team.merge") {
      team = { ...team, heads: team.heads.map((item) => item.sessionId === params.headSessionId ? { ...item, worktree: undefined, merged: { changed: ["parse.rs"], conflicts: [] } } : item) };
      return { merged: { changed: ["parse.rs"], conflicts: [] }, team };
    }
    if (method === "session.create") {
      const item = saved("created", params.agent as AgentKind, "");
      state = { ...state, sessions: [...state.sessions, item] };
      return { ...opened(item), openedExisting: false, nativeResumed: false };
    }
    if (method === "turn.start") return { turnId: "first-turn" };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function connect() {
  await screen.findByRole("button", { name: "Open without a message" });
}

async function openLead() {
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("team.get", { sessionId: "a" }));
}

it("lists a head under its lead and follows the lead's team as heads start and stop", async () => {
  team = { ...team, settings: { enabled: true, members: [{ agent: "muse" }, { agent: "codex" }], minutesPerHead: 30, worktrees: false }, heads: [head("h", "muse", "Parser", "running")] };
  render(<App />);
  await connect();
  // Heads sit under their lead, folded.
  expect(screen.queryByText("Muse Code · Member of Conversation a")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "1 member" }));
  expect(screen.getByText("Muse Code · Member of Conversation a")).toBeTruthy();
  await openLead();
  // Nothing runs across the conversation: a mark beside the composer says
  // what runs, and opens the background view in the dock.
  expect(screen.queryByRole("region", { name: "Members" })).toBeNull();
  expect(await screen.findByTitle("On · Muse Code, Codex · 30 min each")).toBeTruthy();
  fireEvent.click(await screen.findByRole("button", { name: "Background: 1 running in the background" }));
  const region = await screen.findByRole("region", { name: "Members" });
  expect(within(region).getByText("1 running")).toBeTruthy();

  await act(async () => { fireEvent.click(within(region).getByRole("button", { name: "Stop all" })); });
  expect(api.call).toHaveBeenCalledWith("team.stop", { sessionId: "a", headSessionId: undefined });

  // The lead starts a head the list has not seen: the list is read again.
  const snapshots = api.call.mock.calls.filter(([method]) => method === "state.snapshot").length;
  state = { ...state, sessions: [...state.sessions, saved("n", "codex", "Docs", "a")] };
  await act(async () => notify({ method: "team.changed", params: { team: { ...team, heads: [...team.heads, head("n", "codex", "Docs", "running")] } } }));
  await waitFor(() => expect(api.call.mock.calls.filter(([method]) => method === "state.snapshot").length).toBe(snapshots + 1));
  expect(await screen.findByText("Codex · Member of Conversation a")).toBeTruthy();
  expect(within(screen.getByRole("region", { name: "Members" })).getByText("2 running")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Background: 2 running in the background" })).toBeTruthy();

  // Open takes the user to a member's conversation, which names its leader
  // beside its title and in the background view.
  const rows = within(screen.getByRole("region", { name: "Members" })).getAllByRole("listitem");
  fireEvent.click(within(rows[1]).getByRole("button", { name: "Open" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.open", { sessionId: "n", allowReplacement: false, deferStart: true }));
  const leader = await screen.findByRole("button", { name: "Member of Conversation a" });
  expect(leader.className).toContain("header-member-of");
  fireEvent.click(screen.getByRole("button", { name: "Show panel" }));
  fireEvent.click(screen.getByRole("tab", { name: /^Background/ }));
  expect(await screen.findByRole("button", { name: "Open leader" })).toBeTruthy();
});

it("warns beside the composer when a member waits for the user or failed", async () => {
  team = { ...team, settings: { enabled: true, members: [{ agent: "muse" }], minutesPerHead: 30, worktrees: false }, heads: [head("h", "muse", "Parser", "failed")] };
  render(<App />);
  await connect();
  await openLead();
  // A failure the user has not looked at.
  const mark = await screen.findByRole("button", { name: "Background: 1 failed" });
  expect(mark.className).toContain("is-failed");
  fireEvent.click(mark);
  await screen.findByRole("region", { name: "Members" });
  // Seen in the view, it no longer warns.
  await waitFor(() => expect(screen.queryByRole("button", { name: /Background: 1 failed/ })).toBeNull());
});

it("switches delegation on for an open conversation and lets a new Codex conversation lead from the start", async () => {
  render(<App />);
  await connect();
  await openLead();
  expect(screen.queryByRole("region", { name: "Members" })).toBeNull();
  // The team is set on the Collaborate menu's Team page.
  fireEvent.click(screen.getByRole("button", { name: /^Collaborate/ }));
  fireEvent.click(await screen.findByRole("button", { name: /^Team.*Off/ }));
  const popover = await screen.findByRole("dialog", { name: "Collaborate" });
  fireEvent.click(within(popover).getByRole("switch", { name: /Let this conversation lead a team/ }));
  fireEvent.click(within(popover).getByRole("button", { name: "Add member" }));
  fireEvent.change(within(popover).getByRole("combobox", { name: /-1's Agent$/ }), { target: { value: "muse" } });
  await act(async () => { fireEvent.click(within(popover).getByRole("button", { name: "Save" })); });
  expect(api.call).toHaveBeenCalledWith("team.configure", { sessionId: "a", settings: { enabled: true, members: [{ agent: "muse" }], minutesPerHead: 30, worktrees: false } });
  await waitFor(() => expect(screen.getByTitle("On · Muse Code · 30 min each")).toBeTruthy());
  // On without members is the control's state, not a box of its own.
  expect(screen.queryByRole("region", { name: "Members" })).toBeNull();
  expect(screen.queryByRole("button", { name: /^Background:/ })).toBeNull();

  // The start page has the same Collaborate menu; its team is the new conversation's.
  fireEvent.click(screen.getByRole("button", { name: /New session\s*Ctrl\+N/ }));
  fireEvent.click(await screen.findByRole("button", { name: /^Collaborate/ }));
  fireEvent.click(await screen.findByRole("button", { name: /^Team.*Off/ }));
  const picker = await screen.findByRole("dialog", { name: "Collaborate" });
  fireEvent.click(within(picker).getByRole("switch", { name: /Let this conversation lead a team/ }));
  const send = screen.getByRole("button", { name: "Send prompt" }) as HTMLButtonElement;
  fireEvent.change(screen.getByRole("textbox", { name: /Describe a task/ }), { target: { value: "Split the refactor" } });
  // On with no member is refused before anything starts, and says why.
  fireEvent.click(send);
  expect(screen.getByText("The team is not ready: add at least one member, or switch Team off.")).toBeTruthy();
  expect(api.call).not.toHaveBeenCalledWith("session.create", expect.anything());
  const group = screen.getByRole("dialog", { name: "Collaborate" });
  fireEvent.click(within(group).getByRole("button", { name: "Add member" }));
  fireEvent.change(within(group).getByRole("combobox", { name: /-1's Agent$/ }), { target: { value: "claude" } });
  expect(screen.queryByText("The team is not ready: add at least one member, or switch Team off.")).toBeNull();
  fireEvent.click(send);
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "codex", team: { enabled: true, members: [{ agent: "claude" }], minutesPerHead: 30, worktrees: false } })));
  // The next new conversation starts without a team again.
  fireEvent.click(await screen.findByRole("button", { name: /New session\s*Ctrl\+N/ }));
  fireEvent.click(await screen.findByRole("button", { name: /^Collaborate/ }));
  expect(await screen.findByRole("button", { name: /^Team.*Off/ })).toBeTruthy();
});

// A run's setup is not lost to writing its task, nor its task sent as a message.
it("keeps a competition's setup while its task is written, and takes Enter there to its Start", async () => {
  // Members need a model to take part.
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method === "agent.list"
    ? { agents: (["codex", "claude", "muse"] as const).map((id) => ({ ...descriptor(id), models: [`${id}-model`] })) }
    : base(method, params));
  render(<App />);
  await connect();
  fireEvent.click(screen.getByRole("button", { name: /^Collaborate/ }));
  fireEvent.click(await screen.findByRole("button", { name: /^Competition/ }));
  expect(screen.getByText("Write the task in the composer first.")).toBeTruthy();
  const box = screen.getByRole("textbox", { name: /Describe a task/ });
  fireEvent.pointerDown(box);
  act(() => { box.focus(); });
  fireEvent.change(box, { target: { value: "Add a rate limit" } });
  const start = await screen.findByRole("button", { name: "Start · 2 Agents" });
  expect((start as HTMLButtonElement).disabled).toBe(false);
  fireEvent.keyDown(box, { key: "Enter" });
  expect(document.activeElement).toBe(start);
  expect(api.call).not.toHaveBeenCalledWith("session.create", expect.anything());
});

it("says why a merged member opens read-only", async () => {
  const merged = "This member worked in its own worktree, which Synchord removed once its changes were merged back into its leader's checkout. Its conversation can be read here but not continued.";
  const open = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => (
    method === "session.open" && params.sessionId === "h" ? { ...opened(state.sessions[1]), unavailableReason: merged } : open(method, params)
  ));
  render(<App />);
  await connect();
  fireEvent.click(screen.getByRole("button", { name: "1 member" }));
  fireEvent.click(screen.getByRole("button", { name: /Parser.*Member of Conversation a/ }));
  const note = await screen.findByText(/merged back into its leader's checkout and removed/);
  expect(note.getAttribute("title")).toBe(merged);
  expect(note.textContent).toContain("continue the work in the leader");
});

it("merges a stopped member's kept worktree back from the background view", async () => {
  team = { ...team, settings: { enabled: true, members: [{ agent: "muse" }], minutesPerHead: 30, worktrees: true }, heads: [{ ...head("h", "muse", "Parser", "stopped"), worktree: "/state/team-worktrees/h" }] };
  const confirm = vi.spyOn(globalThis, "confirm").mockReturnValue(true);
  render(<App />);
  await connect();
  await openLead();
  fireEvent.click(await screen.findByRole("button", { name: /^Background:/ }));
  const region = await screen.findByRole("region", { name: "Members" });
  await act(async () => { fireEvent.click(within(region).getByRole("button", { name: "Merge back" })); });
  expect(confirm).toHaveBeenCalled();
  expect(api.call).toHaveBeenCalledWith("team.merge", { sessionId: "a", headSessionId: "h" });
  // The team the service answers with: merged, its worktree gone.
  expect(await within(region).findByText(/merged 1 file/)).toBeTruthy();
  expect(within(region).queryByRole("button", { name: "Merge back" })).toBeNull();
  confirm.mockRestore();
});

it("shows the members a lead's hydra block started in its reply, and opens one", async () => {
  const recorded = [
    { sessionId: "a", turnId: "t", seq: 1, event: { type: "turn_started", prompt: "Split it", attachments: [] } },
    { sessionId: "a", turnId: "t", seq: 2, event: { type: "agent_message_chunk", text: "Splitting.\n\n```hydra\n[{\"member\": \"muse-1\", \"title\": \"Parser\", \"brief\": \"Fix the parser.\"}]\n```\n" } },
    { sessionId: "a", turnId: "t", seq: 3, event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
  ];
  team = { ...team, settings: { enabled: true, members: [{ agent: "muse" }], minutesPerHead: 30, worktrees: false }, leadRoute: "block", heads: [{ ...head("h", "muse", "Parser", "running"), member: "muse-1", leadTurnId: "t" }] };
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => (
    method === "session.events" && params.sessionId === "a" ? { events: recorded, hasMore: false, snapshotSeq: 3, compactedPrefixOmitted: false } : base(method, params)
  ));
  render(<App />);
  await connect();
  await openLead();
  const block = (await screen.findByText("Parts for members")).closest(".team-block") as HTMLElement;
  expect(within(block).getByText("muse-1 · Running")).toBeTruthy();
  fireEvent.click(within(block).getByRole("button", { name: "Open" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.open", { sessionId: "h", allowReplacement: false, deferStart: true }));
});
