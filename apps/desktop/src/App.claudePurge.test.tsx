// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";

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


/**
 * Claude Code's purge from a project's dialog, as the app carries it: the
 * conversations it would end open from its plan, and the one on screen
 * reads again once purged, saying in its own words why it cannot go on.
 */
const PURGED = "Claude Code's local data for this conversation's folder was purged, and its native record of this conversation with it. Its saved Synchord record is read-only; it cannot be resumed or replaced.";
const PLAN = `Purge plan for /projects/alpha:

  dir:    /home/p/.claude/projects/-projects-alpha
           project transcripts (.jsonl) and memory/

Dry run: 1 item(s) would be deleted.`;
let purged = false;

const claude: AgentDescriptor = { id: "claude", name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [],
  transports: [{ id: "native", name: "native", available: true, preferred: true, description: "" }] as unknown as AgentDescriptor["transports"] };
const saved = (): DurableSession => ({ sessionId: "c", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "claude", agentVersion: "test", transport: "native", title: "Fix login",
  favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 });
function opened(): CreateSessionResponse {
  return { agent: { id: "claude", name: "Claude Code", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
    ...(purged ? { unavailableReason: PURGED } : {}),
    snapshot: { sessionId: "c", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: purged ? "exited" : "ready", seq: 0, configOptions: [], commands: [], turns: [] } };
}

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  purged = false;
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [claude] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "claude", hiddenBuiltinAgents: [], builtinAgentOrder: ["claude"] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [saved()] };
    if (method === "session.open") return opened();
    if (method === "agent.claudePurge.preview") return { workspacePath: "/projects/alpha", text: PLAN, confirmation: "f", conversations: [{ sessionId: "c", title: "Fix login", workspacePath: "/projects/alpha" }] };
    if (method === "agent.claudePurge.run") { purged = true; return { text: "Purged 1 item for /projects/alpha.\n" }; }
    if (method === "session.launchOptions") return { toolRestrictions: {} };
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.skills") return { sessionId: params.sessionId, entries: [], supportsSteering: false };
    if (method === "agent.startOptions") return { options: [] };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    if (method === "run.list") return { runs: [] };
    if (method === "schedule.list") return { tasks: [], activeRuns: [] };
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    if (method === "nativeHistory.list") return { sessions: [] };
    if (method === "agent.health") return { agents: [] };
    if (method === "git.worktree.list") return { worktrees: [] };
    if (method === "settings.update" || method === "session.focus" || method === "session.update") return params;
    return {};
  });
});
afterEach(cleanup);

async function purgeDialog() {
  fireEvent.click(await screen.findByRole("button", { name: "Name and folders of alpha" }));
  const project = await screen.findByRole("dialog", { name: "Project" });
  fireEvent.click(within(project).getByRole("button", { name: "Purge…" }));
  return screen.findByRole("dialog", { name: "Purge Claude Code's local data for alpha?" });
}

it("opens a conversation the purge would end from its plan, and once purged the one on screen says why it is read-only", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  const dialog = await purgeDialog();
  const ended = await within(dialog).findByRole("region", { name: "This Synchord conversation can afterwards only be read, not continued:" });
  fireEvent.click(within(ended).getByRole("button", { name: "Fix login" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.open", { sessionId: "c", allowReplacement: false, deferStart: true }));
  expect(screen.queryByRole("dialog", { name: /Purge Claude Code/ })).toBeNull();

  const again = await purgeDialog();
  fireEvent.click(await within(again).findByRole("checkbox", { name: "I understand that what is purged cannot be recovered." }));
  fireEvent.click(within(again).getByRole("button", { name: "Purge" }));
  await within(again).findByText("Claude Code reported:");
  await waitFor(() => expect(api.call.mock.calls.filter(([method]) => method === "session.open")).toHaveLength(2));
  const note = await screen.findByText(PURGED);
  expect(note.classList.contains("composer-note")).toBe(true);
});
