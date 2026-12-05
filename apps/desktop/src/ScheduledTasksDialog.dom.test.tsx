// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: api.call, listenAgentdNotifications: async () => () => undefined }));
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import { LocaleProvider } from "./locale";
import { ScheduledTaskEditor } from "./ScheduledTaskEditor";
import { ScheduledTasksDialog } from "./ScheduledTasksDialog";

beforeEach(() => { vi.clearAllMocks(); });
afterEach(cleanup);

const agents = [{ id: "codex", name: "Codex", available: true, models: ["gpt-5.6-luna"], reasoningEfforts: ["low", "high"], capabilities: [] }] as unknown as AgentDescriptor[];
const sessions = [{ sessionId: "s1", title: "Fix the login timeout", agent: "codex", workspacePath: "/w" }] as unknown as DurableSession[];
const task = { id: "task-1", revision: 3, paused: false, deleted: false, nextRunAtUnixMs: Date.now() + 3_600_000, createdAtUnixMs: 1, updatedAtUnixMs: 1,
  definition: { name: "Morning check", prompt: "Check the CI.", timing: { timeZone: "UTC", recurrence: { type: "daily", hour: 9, minute: 0 } }, destination: { type: "same_session", session_id: "s1" }, selection: {} } };

// The Scheduled page reads the service's tasks and asks for changes with
// each task's revision; the editor sends an explicit zone and destination.
it("lists a task with when and where it runs, and runs it now and pauses it with its revision", async () => {
  api.call.mockImplementation(async (method: string) => method === "schedule.list" ? { tasks: [task], activeRuns: [] } : { task, run: null });
  render(<ScheduledTasksDialog agents={agents} connected folders={["/w"]} onClose={() => undefined} onOpenConversation={() => undefined} sessions={sessions} />);
  const card = await screen.findByRole("region", { name: "Morning check" });
  expect(within(card).getByText("Daily at 09:00 · UTC")).toBeTruthy();
  expect(within(card).getByText("In “Fix the login timeout”")).toBeTruthy();
  fireEvent.click(within(card).getByRole("button", { name: "Run now" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("schedule.runNow", expect.objectContaining({ taskId: "task-1", revision: 3, requestId: expect.any(String) })));
  fireEvent.click(within(card).getByRole("button", { name: "Pause" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("schedule.pause", { taskId: "task-1", revision: 3 }));
});

it("schedules a prompt in this conversation daily in an explicit zone, and refuses a command", async () => {
  api.call.mockResolvedValue({ task, run: null });
  const onSaved = vi.fn();
  render(<ScheduledTaskEditor agents={agents} conversation={{ sessionId: "s1", title: "Fix the login timeout", agent: "codex", workspacePath: "/w" }} folders={["/w"]} onClose={() => undefined} onSaved={onSaved} />);
  fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "Morning check" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Prompt" }), { target: { value: "/review" } });
  expect(screen.getByRole("alert").textContent).toContain("cannot be scheduled");
  expect((screen.getByRole("button", { name: "Schedule" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.change(screen.getByRole("textbox", { name: "Prompt" }), { target: { value: "Check the CI." } });
  fireEvent.change(screen.getByLabelText("Time zone"), { target: { value: "UTC" } });
  fireEvent.click(screen.getByRole("button", { name: "Schedule" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(api.call).toHaveBeenCalledWith("schedule.create", expect.objectContaining({
    paused: false,
    definition: { name: "Morning check", prompt: "Check the CI.", timing: { timeZone: "UTC", recurrence: { type: "daily", hour: 9, minute: 0 } }, destination: { type: "same_session", session_id: "s1" }, selection: {} },
  }));
});

// Seen in the first real run: a finished run showed its turn's
// stop reason, "completed", in English under "完成"; a run that did not run
// says why in the reader's language.
it("says why a run did not run, in the reader's words, and nothing more for one that finished", async () => {
  const run = (sequence: number, status: string, detail: string) => ({ id: `run-${sequence}`, taskId: "task-1", sequence, definitionRevision: 3, scheduledAtUnixMs: Date.now() - sequence * 60_000,
    createdAtUnixMs: 1, startedAtUnixMs: status === "missed" ? null : Date.now() - sequence * 60_000, endedAtUnixMs: Date.now(), missedThroughUnixMs: null, manual: false, status, sessionId: "s1",
    turnId: null, effectiveSelection: null, worktreeId: null, worktreePath: null, detail, replyPreview: "", outputChanged: true, usage: { elapsedMs: 2_000, observedToolCalls: 0, tokens: null, unavailableReason: null } });
  api.call.mockImplementation(async (method: string) => method === "schedule.list" ? { tasks: [task], activeRuns: [] }
    : method === "schedule.runs" ? { runs: [run(1, "completed", "completed"), run(2, "missed", "Trigger missed while the service was stopped or its clock advanced; no catch-up prompt was sent")], nextBeforeSequence: null } : { task, run: null });
  render(<LocaleProvider locale="zh-Hans"><ScheduledTasksDialog agents={agents} connected folders={["/w"]} onClose={() => undefined} onOpenConversation={() => undefined} sessions={sessions} /></LocaleProvider>);
  const card = await screen.findByRole("region", { name: "Morning check" });
  fireEvent.click(within(card).getByRole("button", { name: /最近的运行/ }));
  await waitFor(() => expect(card.querySelectorAll(".schedule-run")).toHaveLength(2));
  const [done, missed] = [...card.querySelectorAll(".schedule-run")];
  expect(done.querySelector("small")).toBeNull();
  expect(done.textContent).not.toContain("completed");
  expect(missed.querySelector("small")?.textContent).toBe("到点时 Synchord 的服务没在运行，或电脑的时钟跳过了这一刻：这次没有发，也不会补发。");
});
