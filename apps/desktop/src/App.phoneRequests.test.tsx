// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { PhoneDesktopRequest, PhoneLocalStatus, PhoneWorkflowStop } from "./phoneContract";
import { readSequentialRuns, writeSequentialRuns, type SequentialRun } from "./sequentialWorkflow";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), listen: vi.fn(), respond: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  respondAgentdRequest: api.respond,
  listenAgentd: api.listen,
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));
// The desktop host's side of the phone page.
const phone = vi.hoisted(() => ({ pending: vi.fn(), publish: vi.fn(), complete: vi.fn(), onStop: vi.fn(), onStatus: vi.fn() }));
vi.mock("./phoneHost", async (original) => ({
  ...await original<typeof import("./phoneHost")>(),
  phoneGetPendingRequests: phone.pending,
  phonePublishWorkflows: phone.publish,
  phoneCompleteWorkflowStop: phone.complete,
  onPhoneWorkflowStop: phone.onStop,
  onPhoneStatus: phone.onStatus,
}));

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native", title: "Conversation a", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const opened: CreateSessionResponse = {
  agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions: [], turns: [], commands: [], acceptsImagePrompts: true },
};
const approval = (id: number, approvalId: string, title: string, requestId: string): PhoneDesktopRequest => ({
  id, method: "approval.request", requestId, connectionId: "c1",
  params: { sessionId: "a", turnId: "t1", approvalId, title, options: [{ optionId: "allow", label: "Allow" }] },
});

const reviewer: DurableSession = { ...saved, sessionId: "b", title: "Conversation b" };

let notify: (notification: { method: string; params: unknown }) => void;
let stopWorkflow: (stop: PhoneWorkflowStop) => void;
let phoneStatus: (status: PhoneLocalStatus) => void;

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  const state: GetDurableStateResponse = {
    schemaVersion: 1,
    settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved, reviewer],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.respond.mockResolvedValue(undefined);
  api.listen.mockImplementation(async (_onRequest: unknown, onNotification: typeof notify) => {
    notify = onNotification;
    return () => undefined;
  });
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened;
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "turn.cancel") return { cancelled: true };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
  phone.pending.mockResolvedValue({ connectionId: "c1", requests: [] });
  phone.publish.mockResolvedValue({ workflowRevision: 1 });
  phone.complete.mockResolvedValue({ recorded: true });
  phone.onStop.mockImplementation(async (handler: typeof stopWorkflow) => {
    stopWorkflow = handler;
    return () => undefined;
  });
  phone.onStatus.mockImplementation(async (handler: typeof phoneStatus) => {
    phoneStatus = handler;
    return () => undefined;
  });
});
afterEach(cleanup);

it("takes up the requests the host still holds, answers with their keys, and leaves a phone's answer alone", async () => {
  phone.pending.mockResolvedValue({ connectionId: "c1", requests: [approval(5, "ap1", "Run cat config.toml", "r1"), approval(6, "ap2", "Run ls", "r2")] });
  render(<App />);
  // Held by the host from before this window loaded: shown without a new request arriving.
  const first = await screen.findByRole("alertdialog");
  expect(within(first).getByText("Run cat config.toml")).toBeTruthy();
  fireEvent.click(within(first).getByRole("button", { name: "Allow" }));
  await waitFor(() => expect(api.respond).toHaveBeenCalledWith(5, { optionId: "allow" }, { requestId: "r1", connectionId: "c1" }));
  const second = await screen.findByText("Run ls");
  expect(second).toBeTruthy();
  // Answered on a paired phone: the host dismisses it by its key, and waits for nothing from here.
  await act(async () => notify({ method: "approval.dismiss", params: { approvalId: "ap2", requestId: "r2", connectionId: "c1" } }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(api.respond).toHaveBeenCalledTimes(1);
});

/**
 * An Antigravity subagent asks while its parent's turn is over (measured on
 * 2.19.1). Answering used to mark the conversation running, which nothing
 * then took back: no turn was running to end.
 */
it("leaves a conversation ready after an approval answered while none of its turns ran", async () => {
  phone.pending.mockResolvedValue({ connectionId: "c1", requests: [approval(5, "ap1", "Run echo hi", "r1")] });
  const { container } = render(<App />);
  const row = () => [...container.querySelectorAll(".session-row")].find((item) => item.textContent?.includes("Conversation a"));
  const dialog = await screen.findByRole("alertdialog");
  // While it waits, the conversation says so.
  await waitFor(() => expect(row()?.getAttribute("data-state")).toBe("approval"));
  fireEvent.click(within(dialog).getByRole("button", { name: "Allow" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(row()?.getAttribute("data-state")).not.toBe("running");
  expect(row()?.getAttribute("data-state")).not.toBe("approval");
  // A turn that does run is still said to: the request never hid it.
  await act(async () => notify({ method: "session.event", params: { event: { sessionId: "a", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "go", attachments: [] } } } }));
  await waitFor(() => expect(row()?.getAttribute("data-state")).toBe("running"));
});

it("does not show an error for an answer the host no longer waits for", async () => {
  phone.pending.mockResolvedValue({ connectionId: "c1", requests: [approval(5, "ap1", "Run cat config.toml", "r1")] });
  api.respond.mockRejectedValue(new Error("remote RPC error -32040: This request is no longer pending."));
  render(<App />);
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Allow" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(screen.queryByText(/no longer pending/)).toBeNull();
});

const run = (): SequentialRun => ({
  id: "run-1", recipeId: "implement-review", recipeName: "Implement, then review", createdAtUnixMs: 1, updatedAtUnixMs: 2, currentStepIndex: 0, status: "ready_to_send",
  taskPrompt: "Fix the pool", preparedPrompt: "Fix the pool", preparedStepId: "s1",
  steps: [
    { id: "s1", role: "implement", sessionId: "a", workspacePath: "/projects/alpha", status: "ready_to_send" },
    { id: "s2", role: "review", sessionId: "b", workspacePath: "/projects/alpha", status: "pending" },
  ],
});

it("tells the phone of the workflow runs, and stops one from there with its own turn", async () => {
  expect(writeSequentialRuns([run()], "run-1")).toBe(true);
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  await waitFor(() => expect(phone.publish).toHaveBeenCalledWith([expect.objectContaining({ id: "run-1", canStop: true })]));
  expect(JSON.stringify(phone.publish.mock.calls)).not.toContain("Fix the pool");
  // Another run's name is not this one's to stop.
  await act(async () => { stopWorkflow({ requestId: "w0", runId: "run-0", workflowRevision: 1 }); });
  await waitFor(() => expect(phone.complete).toHaveBeenCalledWith({ requestId: "w0", accepted: false }));
  await act(async () => { stopWorkflow({ requestId: "w1", runId: "run-1", workflowRevision: 1 }); });
  await waitFor(() => expect(phone.complete).toHaveBeenCalledWith({ requestId: "w1", accepted: true }));
  expect(readSequentialRuns().runs[0].status).toBe("stopped");
  // Nothing was running for it: no turn is cancelled, and the phone sees it stopped.
  expect(api.call.mock.calls.some(([method]) => method === "turn.cancel")).toBe(false);
  await waitFor(() => expect(phone.publish).toHaveBeenLastCalledWith([expect.objectContaining({ id: "run-1", status: "stopped", canStop: false })]));
});

it("waits for a step being sent, then stops the turn it started and no other", async () => {
  expect(writeSequentialRuns([run()], "run-1")).toBe(true);
  const answered = api.call.getMockImplementation()!;
  let started!: (response: { turnId: string }) => void;
  api.call.mockImplementation(async (method: string, ...rest: unknown[]) => method === "turn.start"
    ? new Promise((resolve) => { started = resolve; })
    : answered(method, ...rest));
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  await waitFor(() => expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ }).disabled).toBe(false));
  fireEvent.click(screen.getByRole("button", { name: "Continue taking turns" }));
  fireEvent.click(within(screen.getByRole("dialog", { name: "Collaborate" })).getByRole("button", { name: /Continue taking turns/ }));
  const dialog = await screen.findByRole("dialog", { name: "Take turns: implement → review → revise" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Send this step" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("turn.start", expect.objectContaining({ sessionId: "a", prompt: "Fix the pool" })));

  // Asked to stop while the step is on its way: nothing is answered, and
  // nothing cancelled, until the step has its turn.
  await act(async () => { stopWorkflow({ requestId: "w1", runId: "run-1", workflowRevision: 1 }); });
  await act(async () => { await new Promise((settle) => setTimeout(settle, 30)); });
  expect(phone.complete).not.toHaveBeenCalled();
  expect(readSequentialRuns().runs[0].status).toBe("ready_to_send");

  await act(async () => { started({ turnId: "t9" }); });
  await waitFor(() => expect(phone.complete).toHaveBeenCalledWith({ requestId: "w1", accepted: true }));
  expect(api.call.mock.calls.filter(([method]) => method === "turn.cancel")).toEqual([["turn.cancel", { sessionId: "a", turnId: "t9" }]]);
  expect(readSequentialRuns().runs[0]).toMatchObject({ status: "stopped", steps: [{ status: "cancelled", turnId: "t9" }, { status: "pending" }] });
  // The open dialog shows the stop: there is no step left to send from it.
  expect(within(dialog).queryByRole("button", { name: "Send this step" })).toBeNull();
});

it("says the stop is not known to have worked when the turn could not be asked to stop", async () => {
  expect(writeSequentialRuns([run()], "run-1")).toBe(true);
  const answered = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, ...rest: unknown[]) => {
    if (method === "turn.start") return { turnId: "t9" };
    if (method === "turn.cancel") throw new Error("remote RPC error -32000: the Agent did not answer");
    return answered(method, ...rest);
  });
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  await waitFor(() => expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ }).disabled).toBe(false));
  fireEvent.click(screen.getByRole("button", { name: "Continue taking turns" }));
  fireEvent.click(within(screen.getByRole("dialog", { name: "Collaborate" })).getByRole("button", { name: /Continue taking turns/ }));
  fireEvent.click(within(await screen.findByRole("dialog", { name: "Take turns: implement → review → revise" })).getByRole("button", { name: "Send this step" }));
  await waitFor(() => expect(readSequentialRuns().runs[0].status).toBe("running"));
  await act(async () => { stopWorkflow({ requestId: "w1", runId: "run-1", workflowRevision: 1 }); });
  await waitFor(() => expect(phone.complete).toHaveBeenCalledWith({ requestId: "w1", accepted: false }));
  // No further step is sent all the same.
  expect(readSequentialRuns().runs[0].status).toBe("stopped");
});

it("tells the host of the runs again when phone access comes back on", async () => {
  expect(writeSequentialRuns([run()], "run-1")).toBe(true);
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  await waitFor(() => expect(phone.publish).toHaveBeenCalled());
  const status = (listening: boolean) => ({ enabled: listening, listening } as PhoneLocalStatus);
  const told = () => phone.publish.mock.calls.length;
  let before = told();
  // Already listening, or a change that leaves it so: nothing to say again.
  await act(async () => { phoneStatus(status(true)); phoneStatus(status(true)); });
  expect(told()).toBe(before);
  // Off, where the host forgets what it was told; then on again.
  await act(async () => { phoneStatus(status(false)); });
  expect(told()).toBe(before);
  await act(async () => { phoneStatus(status(true)); });
  expect(told()).toBe(before + 1);
  expect(phone.publish).toHaveBeenLastCalledWith([expect.objectContaining({ id: "run-1", canStop: true })]);
});
