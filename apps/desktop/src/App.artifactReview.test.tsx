// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { SessionEvent } from "./generated/SessionEvent";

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

const antigravity: AgentDescriptor = { id: "antigravity", name: "Antigravity", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "antigravity", agentVersion: "2.34.0", transport: "antigravity_server",
  title: "Remember me", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const PLAN = "## Goal\n\nAdd remember me to the login page.\n\n## Changes\n- `rememberMe` sets the cookie's `maxAge` to 30 days.\n- Tests for both cases.\n";
const URI = "file:///home/u/.gemini/antigravity-synchord/brain/c1/plan.md";
const events: SessionEvent[] = [
  { sessionId: "s1", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "/plan add remember me", attachments: [] } },
  { sessionId: "s1", seq: 2, turnId: "t1", event: { type: "tool_call", tool_call_id: "plan-1", title: "Create implementation plan", status: "completed", kind: "edit",
    detail: { type: "artifact", name: "plan.md", summary: "The plan.", path: "/home/u/.gemini/antigravity-synchord/brain/c1/plan.md", content: { text: PLAN }, review: true } } },
  { sessionId: "s1", seq: 3, turnId: "t1", event: { type: "agent_message_chunk", text: "The plan is ready for your review." } },
  { sessionId: "s1", seq: 4, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
] as SessionEvent[];

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [antigravity] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "antigravity", hiddenBuiltinAgents: [], builtinAgentOrder: ["antigravity", "codex", "claude", "grok", "muse"] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [saved] };
    if (method === "session.open") return { agent: { id: "antigravity", name: "Antigravity", version: "2.34.0", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
      snapshot: { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "antigravity_server", runtime: "ready", seq: 4, configOptions: [], commands: [], turns: [{ turnId: "t1", status: "completed" }] } };
    if (method === "session.events") return { events, hasMore: false, snapshotSeq: 4, compactedPrefixOmitted: false };
    if (method === "session.artifacts.list") return { artifacts: [{ uri: URI, name: "plan.md", kind: "implementation_plan", requestFeedback: true, truncated: false }], reviewPolicy: "asks-for-review" };
    if (method === "session.artifacts.review") return { turnId: "t2", commentCount: (params.comments as unknown[]).length };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method === "session.skills") return { sessionId: params.sessionId, entries: [], supportsSteering: false };
    if (method === "review.list") return { reviews: [] };
    if (method === "run.list") return { runs: [] };
    if (method === "schedule.list") return { tasks: [], activeRuns: [] };
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    if (method === "terminal.closeWorkspace") return {};
    return {};
  });
});
afterEach(cleanup);

async function openPlan() {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button", { name: /Remember me/ })[0]);
  await screen.findByText("The plan is ready for your review.");
  return await waitFor(() => {
    const page = document.querySelector<HTMLElement>(".artifact-document");
    expect(page).toBeTruthy();
    return page!;
  });
}

/** Words of the plan selected as a person's mouse would, the press let go over them. */
function select(page: HTMLElement, words: string) {
  const walker = document.createTreeWalker(page, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const at = node.textContent?.indexOf(words) ?? -1;
    if (at < 0) continue;
    const range = document.createRange();
    range.setStart(node, at);
    range.setEnd(node, at + words.length);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    fireEvent.mouseUp(page);
    return;
  }
  throw new Error(`no "${words}" on the page`);
}
const reviews = () => api.call.mock.calls.filter(([method]) => method === "session.artifacts.review").map(([, params]) => params as Record<string, unknown>);

/**
 * Words selected in Antigravity's
 * plan are commented on in place; the comments wait above the composer and
 * go with the next message as the plan's review, on the lines they came from.
 */
it("sends comments on words of the plan, with what was typed, as its review", async () => {
  const page = await openPlan();
  expect(screen.getByText(/select words to comment on them/)).toBeTruthy();
  select(page, "sets the cookie");
  fireEvent.click(await screen.findByRole("button", { name: "Comment" }));
  const box = within(screen.getByRole("group", { name: "Comment" }));
  expect(box.getByText("“sets the cookie”")).toBeTruthy();
  fireEvent.change(box.getByRole("textbox", { name: "Comment" }), { target: { value: "Make it 14 days." } });
  fireEvent.click(box.getByRole("button", { name: "Comment" }));
  const tray = within(screen.getByRole("group", { name: "Comments for the review" }));
  expect(tray.getByText("1 comment")).toBeTruthy();
  expect(tray.getByText("plan.md · sent with your next message")).toBeTruthy();
  expect(tray.getByText("Make it 14 days.")).toBeTruthy();

  // With nothing typed it can be sent; here a note goes with it.
  const composer = screen.getByRole("textbox", { name: /Ask the agent/ }) as HTMLTextAreaElement;
  expect(composer.placeholder).toBe("Anything to add (optional)… sending asks for changes by your comments");
  fireEvent.change(composer, { target: { value: "Keep the tests short." } });
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Send prompt" })); });
  await waitFor(() => expect(reviews()).toHaveLength(1));
  expect(reviews()[0]).toEqual({ sessionId: "s1", decision: "request_changes", artifactUris: [],
    comments: [{ artifactUri: URI, startLine: 6, endLine: 6, selectedText: "sets the cookie", comment: "Make it 14 days." }], prompt: "Keep the tests short." });
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
  await waitFor(() => expect(screen.queryByRole("group", { name: "Comments for the review" })).toBeNull());
});

it("approves the plan with Proceed as its own app does, and a comment can be taken back first", async () => {
  const page = await openPlan();
  select(page, "Tests for both cases.");
  fireEvent.click(await screen.findByRole("button", { name: "Comment" }));
  const box = within(screen.getByRole("group", { name: "Comment" }));
  fireEvent.change(box.getByRole("textbox", { name: "Comment" }), { target: { value: "Name them." } });
  fireEvent.click(box.getByRole("button", { name: "Comment" }));
  const tray = within(screen.getByRole("group", { name: "Comments for the review" }));
  fireEvent.click(tray.getByRole("button", { name: "Remove comment: Name them." }));
  expect(screen.queryByRole("group", { name: "Comments for the review" })).toBeNull();

  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Proceed" })); });
  await waitFor(() => expect(reviews()).toHaveLength(1));
  expect(reviews()[0]).toEqual({ sessionId: "s1", decision: "approve", artifactUris: [URI], comments: [] });
  expect(api.call.mock.calls.some(([method]) => method === "turn.start")).toBe(false);
});
