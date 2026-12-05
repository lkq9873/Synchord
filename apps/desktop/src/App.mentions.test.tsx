// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { ListContextMentionsResponse } from "./generated/ListContextMentionsResponse";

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

const antigravity: AgentDescriptor = { id: "antigravity", name: "Antigravity", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "c", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "antigravity", agentVersion: "2.34.0", transport: "antigravity_server", title: "Conversation c", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const opened: CreateSessionResponse = {
  agent: { id: "antigravity", name: "Antigravity", version: "2.34.0", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: "c", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "antigravity_server", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [], acceptsImagePrompts: true },
};
// As antigravity_server/session/mentions.rs lists them on 2.34.0.
const references: ListContextMentionsResponse = {
  candidates: [
    { kind: "conversation", id: "conv-1", label: "Login rate limit", description: "12 step(s)", stepCount: 12, sizeBytes: 40_000, estimatedTokens: 10_000, oversized: false },
    { kind: "conversation", id: "conv-2", label: "Long audit", stepCount: 900, sizeBytes: 700_000, estimatedTokens: 175_000, oversized: true,
      sizeWarning: "Too large to attach (684 KiB, ~175000 tokens; limit is 512 KiB / ~131072 tokens). Compact that conversation or quote a specific artifact instead." },
    { kind: "terminal", id: "proc-7", label: "dev server", description: "npm run dev", lastCommand: "npm run dev", oversized: false },
    { kind: "rule", id: "file:///projects/alpha/.agent/rules/style.md", label: "style.md", description: "House style", oversized: false },
  ],
  conversationWarnBytes: 131_072, conversationMaxBytes: 524_288, terminalMaxBytes: 32_768,
};

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = () => undefined;
  const state: GetDurableStateResponse = {
    schemaVersion: 1,
    settings: { preferredAgent: "antigravity", hiddenBuiltinAgents: [], builtinAgentOrder: ["antigravity", "claude", "codex", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [antigravity] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened;
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "workspace.suggestFiles") return { suggestions: [{ path: "src/login.ts" }], truncated: false };
    if (method === "session.mentions.list") return references;
    if (method === "turn.start") return { turnId: "t1" };
    if (method === "session.skills") return { sessionId: "c", entries: [], supportsSteering: true };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    if (method === "run.list") return { runs: [] };
    if (method === "schedule.list") return { tasks: [], activeRuns: [] };
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    if (method === "nativeHistory.list") return { sessions: [] };
    if (method === "agent.health") return { agents: [] };
    return {};
  });
});
afterEach(cleanup);

async function openConversation() {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation c.*Antigravity/ }));
  const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  await waitFor(() => expect(composer().disabled).toBe(false));
  return composer;
}

it("lists Antigravity's past conversations, terminals and rules beside the files in the @ menu, and sends the one chosen with the message", async () => {
  const composer = await openConversation();
  fireEvent.change(composer(), { target: { value: "Compare with @lo" } });
  const list = await screen.findByRole("listbox", { name: "Files and references" });
  await within(list).findByRole("option", { name: /Login rate limit/ });
  expect(api.call).toHaveBeenCalledWith("session.mentions.list", { sessionId: "c", kinds: ["conversation", "terminal", "rule"], query: "lo", limit: 30 });
  expect(within(list).getAllByRole("group").map((group) => group.getAttribute("aria-labelledby") && document.getElementById(group.getAttribute("aria-labelledby")!)?.textContent))
    .toEqual(["Files1", "Past conversations2", "Terminals1", "Rules1"]);
  expect(within(list).getByRole("option", { name: /Login rate limit/ }).textContent).toContain("12 steps");
  // Too large to attach: greyed, saying why, and not taken.
  const long = within(list).getByRole("option", { name: /Long audit/ });
  expect(long.getAttribute("aria-disabled")).toBe("true");
  expect(long.textContent).toContain("Too large to attach: 684 KiB, over the 512 KiB limit. Compact that conversation first.");
  fireEvent.click(long);
  expect(composer().value).toBe("Compare with @lo");
  expect(within(list).getByRole("option", { name: /dev server/ }).textContent).toContain("npm run dev");

  fireEvent.click(within(list).getByRole("option", { name: /Login rate limit/ }));
  await waitFor(() => expect(composer().value).toBe("Compare with "));
  expect(screen.queryByRole("listbox", { name: "Files and references" })).toBeNull();
  const remove = screen.getByRole("button", { name: "Remove Login rate limit" });
  expect(remove.closest("span")?.textContent).toContain("Past conversation");
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);

  fireEvent.change(composer(), { target: { value: "Compare with this one" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({
    sessionId: "c", prompt: "Compare with this one", mentions: [{ kind: "conversation", id: "conv-1", title: "Login rate limit" }],
  })));
  expect(screen.queryByRole("button", { name: "Remove Login rate limit" })).toBeNull();
});

it("takes a terminal and a rule with what Antigravity needs of them, and lets one go before the message is sent", async () => {
  const composer = await openConversation();
  const choose = async (name: RegExp) => {
    fireEvent.change(composer(), { target: { value: `${composer().value}@` } });
    const list = await screen.findByRole("listbox", { name: "Files and references" });
    fireEvent.click(await within(list).findByRole("option", { name }));
  };
  await choose(/dev server/);
  await choose(/style\.md/);
  await choose(/Login rate limit/);
  fireEvent.click(screen.getByRole("button", { name: "Remove Login rate limit" }));
  fireEvent.change(composer(), { target: { value: "Why does this fail?" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({
    prompt: "Why does this fail?",
    mentions: [
      { kind: "terminal", processId: "proc-7", name: "dev server", lastCommand: "npm run dev" },
      { kind: "rule", rulePath: "file:///projects/alpha/.agent/rules/style.md", ruleName: "style.md", description: "House style" },
    ],
  })));
});

/** The conversation with a turn running, which takes words into it (supportsSteering). */
function running(extra: (method: string, params: Record<string, unknown>) => unknown = () => undefined) {
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    const own = extra(method, params);
    if (own !== undefined) return own;
    if (method === "session.open") return { ...opened, snapshot: { ...opened.snapshot, runtime: "running", acceptsTurnSteering: true, turns: [{ turnId: "active-turn", status: "running" }] } };
    return original(method, params);
  });
}

async function chooseLogin(composer: () => HTMLTextAreaElement) {
  fireEvent.change(composer(), { target: { value: "@lo" } });
  const list = await screen.findByRole("listbox", { name: "Files and references" });
  fireEvent.click(await within(list).findByRole("option", { name: /Login rate limit/ }));
  await waitFor(() => expect(composer().value).toBe(""));
}

it("queues a message with its references while a turn runs, and shows them on the waiting message", async () => {
  running((method, params) => method === "turn.enqueue" ? { queued: [{ id: "q1", prompt: params.prompt, queuedAtUnixMs: 1,
    mentions: [{ id: "m1", summary: { kind: "conversation", id: "conv-1", label: "Login rate limit" } }] }] } : undefined);
  const composer = await openConversation();
  await chooseLogin(composer);
  // Nothing says to wait for the turn any more.
  expect(screen.queryByText(/References go with a message that starts a turn/)).toBeNull();
  fireEvent.change(composer(), { target: { value: "Then compare with this" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.enqueue", expect.objectContaining({
    sessionId: "c", prompt: "Then compare with this", mentions: [{ kind: "conversation", id: "conv-1", title: "Login rate limit" }],
  })));
  expect(screen.queryByRole("button", { name: "Remove Login rate limit" })).toBeNull();
  const count = await screen.findByRole("img", { name: "1 reference" });
  expect(count.getAttribute("title")).toBe("Login rate limit");
  // It can still go into the running turn, references and all.
  expect(screen.getByRole("button", { name: "Send now: Then compare with this" })).toBeTruthy();
});

it("sends references into the running turn, and gives them back with the words when the service refuses", async () => {
  localStorage.setItem("synchord.desktop.followUp.v1", "steer");
  let refuse = true;
  running((method) => {
    if (method !== "turn.steer") return undefined;
    if (refuse) throw new Error("Local slash commands take no @ context mentions.");
    return { accepted: true };
  });
  const composer = await openConversation();
  await chooseLogin(composer);
  fireEvent.change(composer(), { target: { value: "Look at this one too" } });
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.steer", expect.objectContaining({
    sessionId: "c", turnId: "active-turn", prompt: "Look at this one too", mentions: [{ kind: "conversation", id: "conv-1", title: "Login rate limit" }],
  })));
  await screen.findByText("Local slash commands take no @ context mentions.");
  expect(composer().value).toBe("Look at this one too");
  expect(screen.getByRole("button", { name: "Remove Login rate limit" })).toBeTruthy();
  refuse = false;
  await act(async () => { fireEvent.keyDown(composer(), { key: "Enter" }); });
  await waitFor(() => expect(screen.queryByRole("button", { name: "Remove Login rate limit" })).toBeNull());
});

it("shows the references a message and a steered message went with, when the conversation is reopened", async () => {
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "session.events") return { hasMore: false, snapshotSeq: 4, compactedPrefixOmitted: false, events: [
      { sessionId: "c", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "Why does this fail?", attachments: [], mentions: [
        { kind: "terminal", id: "proc-7", label: "dev server", description: "npm run dev", selectionBytes: 2048 },
        { kind: "rule", id: "file:///projects/alpha/.agent/rules/style.md", label: "style.md" }] } },
      { sessionId: "c", seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "Looking." } },
      { sessionId: "c", seq: 3, turnId: "t1", event: { type: "turn_steered", prompt: "And this one", mentions: [{ kind: "conversation", id: "conv-1", label: "Login rate limit" }] } },
      { sessionId: "c", seq: 4, turnId: "t1", event: { type: "turn_completed", status: "completed" } },
    ] };
    return original(method, params);
  });
  await openConversation();
  const sent = (await screen.findByText("Why does this fail?")).closest(".user-message")!;
  const chips = within(sent as HTMLElement).getAllByText(/dev server|style\.md/).map((each) => each.closest(".message-attachment")!.textContent);
  expect(chips).toEqual(["dev serverTerminal2 KiB selected", "style.mdRule"]);
  expect(within(sent as HTMLElement).getByText("dev server").closest(".message-attachment")!.getAttribute("title")).toBe("npm run dev");
  const steered = screen.getByText("And this one").closest(".steered-message")!;
  expect(within(steered as HTMLElement).getByText("Login rate limit").closest(".message-attachment")!.textContent).toBe("Login rate limitPast conversation");
});
