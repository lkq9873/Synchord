// @vitest-environment jsdom
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { ApprovalRequest } from "./generated/ApprovalRequest";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";

/**
 * The approval dialog as the user meets it: a live reverse request from the
 * service, routed through `App`, ending in an answer the service receives.
 *
 * The component test covers how a detail is drawn. This covers that the detail
 * the adapter sent is the one drawn, because the failure this whole slice fixes
 * was a wiring failure -- the service knew which files a patch touched and the
 * dialog showed "Apply file changes" anyway.
 */
const api = vi.hoisted(() => ({
  call: vi.fn(),
  connect: vi.fn(),
  disconnect: vi.fn(),
  respond: vi.fn(),
  requests: [] as ((request: { id: number; method: string; params: unknown }) => void)[],
  companion: undefined as undefined | Parameters<typeof import("./rpc").listenCompanionRequests>[0],
}));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: api.disconnect,
  respondAgentdRequest: api.respond,
  listenAgentd: vi.fn().mockImplementation(async (onRequest: (request: { id: number; method: string; params: unknown }) => void) => {
    api.requests.push(onRequest);
    return () => undefined;
  }),
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockImplementation(async (handlers) => { api.companion = handlers; return () => undefined; }),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

const agent: AgentDescriptor = {
  id: "codex", name: "Codex", available: true, capabilities: [], models: ["catalog-model"], reasoningEfforts: [],
};
const session: DurableSession = {
  sessionId: "a", workspaceRoot: "a", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test",
  transport: "native", title: "Conversation a", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2,
};
const openedSession: CreateSessionResponse = {
  agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 },
  openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: "a", workspaceRoot: "a", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [], acceptsImagePrompts: true },
};
const state: GetDurableStateResponse = {
  schemaVersion: 1,
  settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
  projects: [{ workspaceRoot: "a", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
  sessions: [session],
};

const patchApproval: ApprovalRequest = {
  sessionId: "a", turnId: "turn-1", approvalId: "approval-1",
  title: "main.rs, notes.md",
  options: [{ optionId: "accept", label: "Allow once" }, { optionId: "decline", label: "Deny" }],
  detail: {
    tool: {
      type: "file_changes",
      changes: [
        { path: "/projects/alpha/src/main.rs", change: "modified", diff: { text: "@@ -1 +1 @@\n-old\n+new\n" } },
      ],
    },
    reason: "Write outside the sandbox",
    escalations: [{ type: "write_root", path: "/projects/alpha" }],
  },
};

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  api.requests.length = 0;
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.disconnect.mockResolvedValue(undefined);
  api.respond.mockResolvedValue(undefined);
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [agent] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return openedSession;
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function connected() {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  await waitFor(() => expect(api.requests.length).toBeGreaterThan(0));
}

function ask(request: ApprovalRequest) {
  act(() => {
    for (const onRequest of api.requests) {
      onRequest({ id: 7, method: "approval.request", params: request });
    }
  });
}

it("shows the pending change, its reason and what the decision grants, then answers once", async () => {
  await connected();
  ask(patchApproval);

  const dialog = await screen.findByRole("alertdialog");
  expect(dialog.textContent).toContain("main.rs, notes.md");
  expect(screen.getByText("src/main.rs")).toBeTruthy();
  expect(screen.getByText("Write outside the sandbox")).toBeTruthy();
  expect(screen.getByText("Write access to everything under /projects/alpha, for the rest of this session")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Allow once" }));
  await waitFor(() => expect(api.respond).toHaveBeenCalledWith(7, { optionId: "accept" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
});

it("says so when the Agent described nothing, rather than showing an empty dialog", async () => {
  await connected();
  ask({ ...patchApproval, title: "Run command", detail: undefined });

  const dialog = await screen.findByRole("alertdialog");
  expect(dialog.textContent).toContain("did not describe this call beyond its title");

  // Escape denies without selecting an allow option, which is the behaviour the
  // copy in the same dialog promises.
  fireEvent.keyDown(dialog, { key: "Escape" });
  await waitFor(() => expect(api.respond).toHaveBeenCalledWith(7, {}));
});

const planApproval: ApprovalRequest = {
  sessionId: "a", turnId: "turn-1", approvalId: "approval-plan",
  title: "Approve the plan",
  options: [
    { optionId: "plan_accept_edits", label: "Approve and accept edits" },
    { optionId: "plan_ask_before_edits", label: "Approve and ask before edits" },
    { optionId: "plan_bypass_permissions", label: "Approve and bypass permissions" },
    { optionId: "plan_keep_planning", label: "Keep planning" },
  ],
  detail: { plan: "# Plan\n\n1. Add a **failing** test.\n2. Fix the bug.", feedbackOption: "plan_keep_planning", escalations: [] },
};

it("shows a plan to approve as written, and sends the person's words with Keep planning", async () => {
  await connected();
  ask(planApproval);
  const dialog = await screen.findByRole("alertdialog");
  expect(screen.getByRole("heading", { name: "Approve the plan" })).toBeTruthy();
  // The plan is read as Markdown, not as a code dump.
  expect(dialog.querySelector(".approval-plan strong")?.textContent).toBe("failing");
  expect(dialog.textContent).not.toContain("did not describe this call");
  fireEvent.change(screen.getByRole("textbox", { name: /What should change/ }), { target: { value: "  Cover the empty list too. " } });
  fireEvent.click(screen.getByRole("button", { name: "Keep planning" }));
  await waitFor(() => expect(api.respond).toHaveBeenCalledWith(7, { optionId: "plan_keep_planning", feedback: "Cover the empty list too." }));
});

it("approves a plan without the words, which belong to Keep planning", async () => {
  await connected();
  ask(planApproval);
  await screen.findByRole("alertdialog");
  fireEvent.change(screen.getByRole("textbox", { name: /What should change/ }), { target: { value: "unused" } });
  fireEvent.click(screen.getByRole("button", { name: "Approve and accept edits" }));
  await waitFor(() => expect(api.respond).toHaveBeenCalledWith(7, { optionId: "plan_accept_edits" }));
});

// Grok Build's plan card (1.0.77, grok_plan.rs): Approve, Keep planning,
// Abandon. Esc is keep planning too, so the card offers no Cancel beside them.
it("offers Grok Build's plan its own three answers, Esc keeping it in plan mode", async () => {
  await connected();
  ask({ ...planApproval, approvalId: "approval-grok-plan", options: [
    { optionId: "plan_approve", label: "Approve" }, { optionId: "plan_keep_planning", label: "Keep planning" }, { optionId: "plan_abandon", label: "Abandon" }] });
  const dialog = await screen.findByRole("alertdialog");
  expect([...dialog.querySelectorAll(".approval-actions button")].map((button) => button.textContent)).toEqual(["Approve", "Keep planning", "Abandon"]);
  expect(dialog.textContent).toContain("Press Esc to keep planning without approving the plan.");
  expect(dialog.textContent).not.toContain("reject this request");
  fireEvent.click(screen.getByRole("button", { name: "Abandon" }));
  await waitFor(() => expect(api.respond).toHaveBeenCalledWith(7, { optionId: "plan_abandon" }));
});

/**
 * Answered from the companion: only an approval that asks for
 * nothing beyond its call, with one of its own options, while the person
 * allows it; anything more is answered here, where all of it is shown.
 */
it("answers from the companion only a simple approval, with one of its options, while allowed", async () => {
  await connected();
  // Write access kept for the rest of the session is more than the call.
  ask(patchApproval);
  await screen.findByRole("alertdialog");
  act(() => api.companion!.answer({ sessionId: "a", approvalId: "approval-1", optionId: "accept" }));
  await act(async () => { await Promise.resolve(); });
  expect(api.respond).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Deny" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  api.respond.mockClear();

  const simple: ApprovalRequest = { ...patchApproval, approvalId: "approval-2", detail: { tool: patchApproval.detail!.tool } };
  ask(simple);
  await screen.findByRole("alertdialog");
  act(() => api.companion!.answer({ sessionId: "a", approvalId: "approval-2", optionId: "always" }));
  localStorage.setItem("synchord.companion.behavior.v1", JSON.stringify({ actions: false }));
  act(() => api.companion!.answer({ sessionId: "a", approvalId: "approval-2", optionId: "accept" }));
  await act(async () => { await Promise.resolve(); });
  expect(api.respond).not.toHaveBeenCalled();
  localStorage.removeItem("synchord.companion.behavior.v1");
  act(() => api.companion!.answer({ sessionId: "a", approvalId: "approval-2", optionId: "accept" }));
  await waitFor(() => expect(api.respond).toHaveBeenCalledWith(7, { optionId: "accept" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
});
