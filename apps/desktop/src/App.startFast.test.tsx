// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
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

const codex: AgentDescriptor = {
  id: "codex", name: "Codex", available: true, capabilities: ["model_selection", "reasoning_effort"], models: ["gpt-6.2-sol"], reasoningEfforts: ["low", "medium", "high"],
};
const claude: AgentDescriptor = {
  id: "claude", name: "Claude Code", available: true, capabilities: ["model_selection"], models: ["opus", "sonnet"], reasoningEfforts: [],
  transports: [{ id: "native", name: "Claude Code stream JSON", available: true, preferred: true, description: "" }] as unknown as AgentDescriptor["transports"],
};
const muse: AgentDescriptor = {
  id: "muse", name: "Muse Code", available: true, capabilities: ["model_selection"], models: ["muse-spark-1.2"], reasoningEfforts: [],
};

/** A conversation's fast mode as its service reports it (codex_session/speed.rs, claude_session.rs). */
const FAST: SessionConfigOption = { id: "fast_mode", name: "Fast mode", description: "1.5x speed, increased usage", category: "model", currentValue: "off", changeBehavior: "live",
  choices: [{ value: "off", name: "Off" }, { value: "on", name: "On" }] };

let state: GetDurableStateResponse;
let created = 0;
let agents: AgentDescriptor[];
/** Whether the conversation the service makes reports fast mode at all. */
let offered: boolean;
/** Why Claude Code would not take it, where it would not. */
let refusal: string | undefined;

function saved(id: string, agent: DurableSession["agent"]): DurableSession {
  return { sessionId: id, workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent, agentVersion: "test", transport: "native",
    title: "", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
}

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  created = 0;
  agents = [codex, claude];
  offered = true;
  refusal = undefined;
  state = {
    schemaVersion: 1,
    settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents };
    if (method === "state.snapshot") return state;
    if (method === "agent.startOptions") return { options: [] };
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.create") {
      created += 1;
      const item = saved(`created-${created}`, params.agent as DurableSession["agent"]);
      state = { ...state, sessions: [...state.sessions, item] };
      return { agent: { id: item.agent, name: item.agent, version: "test", protocolVersion: 1 }, openedExisting: false, nativeResumed: false, interruptedTurn: false, pendingApprovalsDropped: false,
        snapshot: { sessionId: item.sessionId, workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0,
          configOptions: offered ? [FAST] : [], commands: [], turns: [] } } satisfies CreateSessionResponse;
    }
    if (method === "session.setConfigOption") {
      if (refusal) throw new Error(refusal);
      return { configOptions: [{ ...FAST, currentValue: params.value as string }] };
    }
    if (method === "turn.start") return { turnId: "first-turn" };
    if (method === "session.update") return state.sessions.find((item) => item.sessionId === params.sessionId);
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

const composer = () => screen.getByRole("textbox", { name: /Ask the agent, paste or drop files…|Describe a task, ask a question, or share an idea…/ }) as HTMLTextAreaElement;
const openModelMenu = () => fireEvent.click(document.querySelector<HTMLButtonElement>(".new-conversation .composer-config-trigger")!);
const startBolt = () => document.querySelector(".new-conversation .composer-config-fast");
const sent = () => api.call.mock.calls.map(([method]) => method as string).filter((method) => ["session.create", "session.setConfigOption", "turn.start"].includes(method));

async function sendFirst(text: string) {
  fireEvent.change(composer(), { target: { value: text } });
  fireEvent.click(screen.getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ prompt: text })));
}

/**
 * A conversation's model menu has fast mode, the start
 * page's did not. Chosen there, it is the conversation's before its first
 * message, and the next conversation starts at standard speed again.
 */
it("switches Codex's fast mode on before the first message when it is chosen on the start page", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  openModelMenu();
  const fast = screen.getByRole("switch", { name: "Fast mode" });
  expect(fast.getAttribute("aria-checked")).toBe("false");
  expect(startBolt()).toBeNull();
  fireEvent.click(fast);
  await waitFor(() => expect(startBolt()).toBeTruthy());
  await sendFirst("Fix the flaky test");
  expect(sent()).toEqual(["session.create", "session.setConfigOption", "turn.start"]);
  expect(api.call).toHaveBeenCalledWith("session.setConfigOption", { sessionId: "created-1", configId: "fast_mode", value: "on" });
  // The conversation's own control carries it.
  await waitFor(() => expect(document.querySelector(".conversation-panel .composer-config-fast")).toBeTruthy());

  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(startBolt()).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(created).toBe(2));
  expect(api.call.mock.calls.filter(([method]) => method === "session.setConfigOption")).toHaveLength(1);
});

it("says when the new conversation has no fast mode, and starts it at standard speed", async () => {
  offered = false;
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  openModelMenu();
  fireEvent.click(screen.getByRole("switch", { name: "Fast mode" }));
  await sendFirst("Fix the flaky test");
  expect(sent()).toEqual(["session.create", "turn.start"]);
  expect(await screen.findByText("This conversation has no fast mode (its model or plan does not offer it here), so it runs at standard speed.")).toBeTruthy();
});

it("says why Claude Code would not take fast mode, and still sends the first message", async () => {
  state = { ...state, settings: { ...state.settings, preferredAgent: "claude" } };
  refusal = "Claude Code did not apply the fast mode change.";
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  openModelMenu();
  const fast = screen.getByRole("switch", { name: "Fast mode" });
  // In Claude Code's words, as its conversations have it.
  expect(fast.closest(".model-menu-switch-row")?.textContent).toContain("Faster Opus output. Claude Code decides whether your plan allows it.");
  fireEvent.click(fast);
  await sendFirst("Review the change");
  expect(sent()).toEqual(["session.create", "session.setConfigOption", "turn.start"]);
  expect(await screen.findByText("Fast mode was not switched on (Claude Code did not apply the fast mode change.), so this conversation runs at standard speed.")).toBeTruthy();
});

it("offers fast mode on the start page only for the Agents whose conversations have it", async () => {
  agents = [muse];
  state = { ...state, settings: { ...state.settings, preferredAgent: "muse" } };
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  if (document.querySelector(".new-conversation .composer-config-trigger")) openModelMenu();
  expect(screen.queryByRole("switch", { name: "Fast mode" })).toBeNull();
});
