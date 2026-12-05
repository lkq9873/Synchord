// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { SessionLaunchOptions } from "./generated/SessionLaunchOptions";
import type { SessionTransport } from "./generated/SessionTransport";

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

const NAMES: Record<string, string> = { codex: "Codex", claude: "Claude Code", antigravity: "Antigravity", muse: "Muse Code" };
/** Each Agent's approval modes as its conversation lists them: full access first. */
const MODES: Record<string, [string, string][]> = {
  codex: [["agent-full-access", "Full access"], ["agent", "Approve for me"]],
  claude: [["bypassPermissions", "Bypass permissions"], ["default", "Default"]],
  antigravity: [["full-access", "Full access"], ["ask", "Ask"]],
  muse: [["full-access", "Full access"], ["onRequest", "On request"], ["allowAll", "Allow all in sandbox"]],
};
const TRANSPORTS: Record<string, SessionTransport> = { codex: "native", claude: "native", antigravity: "antigravity_server", muse: "msp" };
let agent: AgentKind = "codex";
let options: SessionLaunchOptions | Error = { toolRestrictions: {} };
let claudeTools: AgentDescriptor["builtinTools"];

function descriptor(id: string): AgentDescriptor {
  return { id: id as AgentKind, name: NAMES[id], available: true, capabilities: [], models: [], reasoningEfforts: [],
    transports: [{ id: TRANSPORTS[id], name: TRANSPORTS[id], available: true, preferred: true, description: "" }] as unknown as AgentDescriptor["transports"], ...(id === "claude" && claudeTools ? { builtinTools: claudeTools } : {}) };
}
const saved = (): DurableSession => ({ sessionId: "c", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent, agentVersion: "test", transport: TRANSPORTS[agent], title: "Conversation c",
  favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 });
function opened(): CreateSessionResponse {
  const permission: SessionConfigOption = { id: "permission_mode", name: "Permissions", category: "mode", currentValue: MODES[agent][1][0], changeBehavior: "live",
    choices: MODES[agent].map(([value, name]) => ({ value, name })) };
  return { agent: { id: agent, name: NAMES[agent], version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
    snapshot: { sessionId: "c", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: TRANSPORTS[agent], runtime: "ready", seq: 0, configOptions: [permission], commands: [], turns: [] } };
}

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  agent = "codex";
  options = { toolRestrictions: {} };
  claudeTools = undefined;
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: ["codex", "claude", "antigravity", "muse"].map(descriptor) };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "muse"] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [saved()] };
    if (method === "session.open") return opened();
    if (method === "session.launchOptions") { if (options instanceof Error) throw options; return options; }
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
    if (method === "settings.update" || method === "session.focus" || method === "session.update") return params;
    return {};
  });
});
afterEach(cleanup);

async function openConversation() {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: new RegExp(`Conversation c.*${NAMES[agent]}`) }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.launchOptions", { sessionId: "c" }));
}
/** The conversation's approval menu opened, and one of its modes by name. */
async function modeMenu() {
  const trigger = await waitFor(() => {
    const found = document.querySelector<HTMLButtonElement>(".composer-configuration-mode .composer-mode-trigger");
    expect(found).not.toBeNull();
    return found!;
  });
  fireEvent.click(trigger);
  const menu = document.querySelector<HTMLElement>(".composer-mode-popover")!;
  return (name: string) => within(menu).getByRole("button", { name: new RegExp(`^${name}`) }) as HTMLButtonElement;
}

it("says beside a Codex conversation's title that it carries an appended prompt and limited tools, and holds back full access its cached search refuses", async () => {
  options = { toolRestrictions: { webSearchMode: "cached" }, appendSystemPrompt: "Answer in English.\nCite files." };
  await openConversation();
  const prompt = await screen.findByRole("img", { name: "Started with these words after the Agent's own system prompt:" });
  expect(prompt.textContent).toBe("Appended prompt");
  expect(prompt.getAttribute("title")).toBe("Started with these words after the Agent's own system prompt:\n\nAnswer in English.\nCite files.");
  const tools = screen.getByRole("img", { name: "Limited when it started:" });
  expect(tools.textContent).toBe("1 tool limited");
  expect(tools.getAttribute("title")).toBe("Limited when it started:\nWeb search: Cached only");
  const choice = await modeMenu();
  expect(choice("Full access").disabled).toBe(true);
  expect(choice("Full access").textContent).toContain("Not in this conversation: it started with web search cached only, which needs a sandbox.");
  expect(choice("Approve for me").disabled).toBe(false);
  fireEvent.click(choice("Full access"));
  expect(api.call.mock.calls.some(([method]) => method === "session.setConfigOption")).toBe(false);
});

it("holds back Muse Code's full access where its sandbox's network was set, and says nothing of a conversation started with neither", async () => {
  agent = "muse";
  options = { toolRestrictions: { sandboxNetwork: "restricted" } };
  await openConversation();
  expect((await screen.findByRole("img", { name: "Limited when it started:" })).getAttribute("title")).toBe("Limited when it started:\nSandbox network: Restricted");
  expect(screen.queryByRole("img", { name: /^Started with these words/ })).toBeNull();
  expect((await modeMenu())("Full access").textContent).toContain("Not in this conversation: it started with its sandbox's network set, which needs a sandbox.");
  cleanup();

  // Neither chosen, or a service that cannot say: nothing beside the title, full access offered.
  for (const answer of [{ toolRestrictions: {} }, new Error("Method not found")]) {
    agent = "codex";
    options = answer;
    vi.clearAllMocks();
    await openConversation();
    const choice = await modeMenu();
    expect(document.querySelector(".header-launch")).toBeNull();
    expect(choice("Full access").disabled).toBe(false);
    cleanup();
  }
});


// Its two limits were offered until 2026-11-29; a conversation started with them keeps them.
it("says beside an earlier Antigravity conversation's title its appended prompt and its two limits, and holds back no mode for them", async () => {
  agent = "antigravity";
  options = { toolRestrictions: { disableWrite: true, disableShell: true }, appendSystemPrompt: "Answer in English." };
  await openConversation();
  const prompt = await screen.findByRole("img", { name: "Started with these words after the Agent's own system prompt:" });
  expect(prompt.getAttribute("title")).toBe("Started with these words after the Agent's own system prompt:\n\nAnswer in English.");
  const tools = screen.getByRole("img", { name: "Limited when it started:" });
  expect(tools.textContent).toBe("2 tools limited");
  expect(tools.getAttribute("title")).toBe("Limited when it started:\nNo file writes\nNo commands");
  // Every mode takes them: full access stays offered.
  const choice = await modeMenu();
  expect(choice("Full access").disabled).toBe(false);
});

it("counts a Claude Code conversation's limited tools from the list its installed version reports", async () => {
  agent = "claude";
  // 2.1.330 as measured: Glob is new, Monitor gone.
  claudeTools = { version: "2.1.330 (Claude Code)", tools: ["Task", "Bash", "Glob", "Read", "Edit", "Write"] };
  options = { toolRestrictions: { allowTools: ["Read", "Edit"] } };
  await openConversation();
  const tools = await screen.findByRole("img", { name: "Limited when it started:" });
  // Of Read, Edit, Write, Bash, Task and Glob, four are not allowed.
  expect(tools.textContent).toBe("4 tools limited");
  expect(tools.getAttribute("title")).toBe("Limited when it started:\nOnly Read, Edit");
});
