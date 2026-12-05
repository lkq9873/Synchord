// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BackgroundTasks } from "./SessionTasksStrip";
import { callAgentd } from "./rpc";
import type { SessionTasks } from "./generated/SessionTasks";
import { updateKey } from "./taskShelf";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });
/** A task's row opens on a press; what it keeps out of the way is there. */
function openRow(label: string) {
  const row = screen.getAllByRole("button").find((button) => button.hasAttribute("aria-expanded") && button.textContent?.includes(label));
  if (!row) throw new Error(`No row for ${label}`);
  fireEvent.click(row);
}
/** What finished is folded under Completed; a press shows it. */
function openCompleted() {
  const fold = screen.getAllByRole("button").find((button) => /^Completed \d+/.test(button.textContent ?? ""));
  if (!fold) throw new Error("No Completed fold");
  if (fold.getAttribute("aria-expanded") !== "true") fireEvent.click(fold);
}
const tasks: SessionTasks = { observing: true, items: [{ id: "task", description: "Build", ambient: false, status: "running", outputFile: "/tmp/task.output", summary: "Compiler output" }], liveBackground: [{ id: "task", description: "Build", ambient: false }, { id: "watch", description: "Watch files", ambient: true }] };

describe("background tasks", () => {
  it("reads the selected task's output on demand and refreshes it", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ output: { text: "build finished", omittedBytes: 32 } });
    render(<BackgroundTasks sessionId="owner" tasks={{ ...tasks, items: [tasks.items[0]], liveBackground: [] }} connected />);
    expect(callAgentd).not.toHaveBeenCalled();
    // Not live, it is under Completed, its output in the opened row.
    expect(screen.queryByText("View output")).toBeNull();
    openCompleted();
    openRow("Build");
    const details = screen.getByText("View output").closest("details")!;
    await act(async () => { details.open = true; fireEvent(details, new Event("toggle")); });
    expect(callAgentd).toHaveBeenCalledWith("task.read", { sessionId: "owner", taskId: "task" });
    expect(screen.getByText("build finished")).toBeTruthy();
    expect(screen.getByText(/32 bytes omitted/)).toBeTruthy();
    vi.mocked(callAgentd).mockResolvedValue({ output: { text: "later output" } });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Refresh output" })); });
    expect(screen.getByText("later output")).toBeTruthy();
  });
  // Antigravity's team: the SWE's final report reached its own
  // conversation and was never forwarded to the parent's.
  it("offers a finished subagent's own final report, with what was left out", () => {
    render(<BackgroundTasks sessionId="owner" connected tasks={{ observing: true, liveBackground: [], items: [
      { id: "swe", description: "SWE Light Orchestrator", kind: "subagent", ambient: false, status: "completed", summary: "Done",
        report: { text: "## Final audit\n\nAll three reviewer rounds passed.", omittedBytes: 64 } },
      { id: "other", description: "Implementer", kind: "subagent", ambient: false, status: "completed" },
    ] }} />);
    openCompleted();
    openRow("SWE Light Orchestrator");
    openRow("Implementer");
    const reports = screen.getAllByText("Its final report");
    expect(reports).toHaveLength(1);
    const report = reports[0].closest("details")!;
    expect(report.textContent).toContain("Final audit");
    expect(report.textContent).toContain("All three reviewer rounds passed.");
    expect(report.textContent).toMatch(/64 bytes omitted/);
  });

  it("keeps ambient watchers visible without counting them as activity", () => {
    render(<BackgroundTasks sessionId="session" tasks={tasks} connected />);
    expect(screen.getByText("1 active in background")).toBeTruthy();
    expect(screen.getByText("Watch files")).toBeTruthy();
    expect(screen.getByText("Compiler output")).toBeTruthy();
    // Where its output is kept, once its row is open.
    openRow("Build");
    expect(screen.getByText("/tmp/task.output")).toBeTruthy();
  });
  it("sends a stop to the owning session without inventing a stopped state", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ accepted: true });
    render(<BackgroundTasks sessionId="owner" tasks={tasks} connected />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Stop task: Build" })); });
    expect(callAgentd).toHaveBeenCalledWith("task.stop", { sessionId: "owner", taskId: "task" });
    expect(screen.queryByText("Stopped")).toBeNull();
    expect(screen.getByText("1 active in background")).toBeTruthy();
  });
  // Muse Code says when a running workflow's live step can be run again
  // (`SessionTask.retryable`); Retry is offered from that alone.
  it("offers Retry where the service says one would land, with the service's words when it refuses", async () => {
    const workflow: SessionTasks = { observing: true, items: [{ id: "wf", description: "Nightly sweep", kind: "workflow", ambient: false, status: "running", retryable: true }], liveBackground: [{ id: "wf", description: "Nightly sweep", ambient: false }] };
    vi.mocked(callAgentd).mockResolvedValueOnce({ accepted: true });
    const { rerender } = render(<BackgroundTasks sessionId="owner" tasks={workflow} connected />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Retry: Nightly sweep" })); });
    expect(callAgentd).toHaveBeenCalledWith("task.retry", { sessionId: "owner", taskId: "wf" });
    vi.mocked(callAgentd).mockRejectedValueOnce(new Error("remote RPC error -32030: This step was retried a moment ago"));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Retry: Nightly sweep" })); });
    expect(screen.getByText("This step was retried a moment ago")).toBeTruthy();
    // Nothing is offered once the service no longer says so.
    rerender(<BackgroundTasks sessionId="owner" tasks={{ ...workflow, items: [{ ...workflow.items[0], retryable: false }] }} connected />);
    expect(screen.queryByRole("button", { name: /^Retry/ })).toBeNull();
    expect(screen.getByRole("button", { name: "Stop task: Nightly sweep" })).toBeTruthy();
  });
  // A held Muse workflow runs on with `task.resume` on 1.4.6 and newer; the
  // service says when (`SessionTask.resumable`), and Resume is offered from
  // that alone, though the held run is not live.
  it("offers Resume on a held workflow where the service says it runs on, with its refusal in the reader's words", async () => {
    const held: SessionTasks = { observing: true, items: [{ id: "wf", description: "Nightly sweep", kind: "workflow", ambient: false, status: "paused", resumable: true }], liveBackground: [] };
    vi.mocked(callAgentd).mockResolvedValueOnce({ accepted: true });
    const { rerender } = render(<BackgroundTasks sessionId="owner" tasks={held} connected />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Resume: Nightly sweep" })); });
    expect(callAgentd).toHaveBeenCalledWith("task.resume", { sessionId: "owner", taskId: "wf" });
    vi.mocked(callAgentd).mockRejectedValueOnce(new Error("remote RPC error -32030: That workflow already ended."));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Resume: Nightly sweep" })); });
    expect(screen.getByText("That workflow already ended.")).toBeTruthy();
    rerender(<BackgroundTasks sessionId="owner" tasks={{ ...held, items: [{ ...held.items[0], resumable: false }] }} connected />);
    expect(screen.queryByRole("button", { name: /^Resume/ })).toBeNull();
  });
  // Pause is offered only where the held run can come back (Muse Code 1.4.6
  // and newer, `SessionTask.pausable`); on 1.4.4 a held run had no way out.
  it("offers Pause on a running workflow only where the service says it can come back", async () => {
    const workflow: SessionTasks = { observing: true, items: [{ id: "wf", description: "Nightly sweep", kind: "workflow", ambient: false, status: "running", pausable: true }], liveBackground: [{ id: "wf", description: "Nightly sweep", ambient: false }] };
    vi.mocked(callAgentd).mockResolvedValueOnce({ accepted: true });
    const { rerender } = render(<BackgroundTasks sessionId="owner" tasks={workflow} connected />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Pause: Nightly sweep" })); });
    expect(callAgentd).toHaveBeenCalledWith("task.pause", { sessionId: "owner", taskId: "wf" });
    rerender(<BackgroundTasks sessionId="owner" tasks={{ ...workflow, items: [{ ...workflow.items[0], pausable: false }] }} connected />);
    expect(screen.queryByRole("button", { name: /^Pause/ })).toBeNull();
  });
  // Muse Code 1.4.8's subagent controls (`muse_subagent_controls.rs`): the
  // service says which lands -- interrupt while it runs, resume once
  // interrupted, reopen once stopped, close once its result is ready.
  it("offers a Muse subagent's own controls where the service says each lands, and closes one for good", async () => {
    const child = { id: "subagent-1", description: "Hold a child turn", kind: "subagent", ambient: false };
    const live: SessionTasks = { observing: true, items: [{ ...child, status: "running", pausable: true, acceptsMessages: true }], liveBackground: [{ id: "subagent-1", description: "Hold a child turn", ambient: false }] };
    vi.mocked(callAgentd).mockResolvedValue({ accepted: true });
    const { rerender } = render(<BackgroundTasks sessionId="owner" tasks={live} connected />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Pause: Hold a child turn" })); });
    expect(callAgentd).toHaveBeenCalledWith("task.pause", { sessionId: "owner", taskId: "subagent-1" });
    expect(screen.queryByRole("button", { name: /^Close/ })).toBeNull();

    // Interrupted: resumed where it yielded, or closed.
    rerender(<BackgroundTasks sessionId="owner" tasks={{ observing: true, liveBackground: [], items: [{ ...child, status: "cancelled", resumable: true, closable: true, error: "Child task cancelled: subagent attempt interrupted: Paused from Synchord" }] }} connected />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Resume: Hold a child turn" })); });
    expect(callAgentd).toHaveBeenCalledWith("task.resume", { sessionId: "owner", taskId: "subagent-1" });
    expect(screen.queryByRole("button", { name: /^Retry/ })).toBeNull();

    // Stopped: reopened as a new attempt from the opened row, which is not live.
    rerender(<BackgroundTasks sessionId="owner" tasks={{ observing: true, liveBackground: [], items: [{ ...child, status: "cancelled", retryable: true, closable: true }] }} connected />);
    expect(screen.queryByRole("button", { name: /^Retry/ })).toBeNull();
    openCompleted();
    openRow("Hold a child turn");
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Retry: Hold a child turn" })); });
    expect(callAgentd).toHaveBeenCalledWith("task.retry", { sessionId: "owner", taskId: "subagent-1" });
    expect(screen.queryByRole("button", { name: /^Resume/ })).toBeNull();

    // Closed for good, said so before it is pressed; a refusal in the reader's words.
    const close = screen.getByRole("button", { name: "Close: Hold a child turn" });
    expect(close.getAttribute("title")).toContain("takes no follow-up, resume or retry afterwards");
    await act(async () => { fireEvent.click(close); });
    expect(callAgentd).toHaveBeenCalledWith("task.close", { sessionId: "owner", taskId: "subagent-1" });
    vi.mocked(callAgentd).mockResolvedValueOnce({ accepted: false });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Close: Hold a child turn" })); });
    expect(screen.getByText("This subagent was already closed, or is still running.")).toBeTruthy();
    // Withdrawn by the service, it is no longer offered.
    rerender(<BackgroundTasks sessionId="owner" tasks={{ observing: true, liveBackground: [], items: [{ ...child, status: "cancelled" }] }} connected />);
    expect(screen.queryByRole("button", { name: /^(Close|Retry|Resume)/ })).toBeNull();
  });
  it("shows refusals and disables controls after disconnect", async () => {
    vi.mocked(callAgentd).mockRejectedValue(new Error("vendor refusal"));
    const { rerender } = render(<BackgroundTasks sessionId="session" tasks={tasks} connected />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Stop task: Build" })); });
    expect(screen.getByRole("alert").textContent).toContain("vendor refusal");
    rerender(<BackgroundTasks sessionId="session" tasks={tasks} connected={false} />);
    expect(screen.queryByRole("button", { name: /Stop task/ })).toBeNull();
    expect(screen.getByText("Background activity unknown")).toBeTruthy();
  });
  it("names a dynamic workflow, with its own name, among the tasks", () => {
    const workflow = { id: "wf", description: "Audit every route", kind: "local_workflow", workflowName: "audit-routes", ambient: false, status: "running", usage: { tokens: 52000, toolCalls: 31, durationMs: 90000 } };
    render(<BackgroundTasks sessionId="session" tasks={{ ...tasks, items: [workflow], liveBackground: [{ id: "wf", description: "Audit every route", ambient: false }] }} connected />);
    expect(screen.getByText("Workflow · audit-routes")).toBeTruthy();
    expect(screen.getByText("Audit every route")).toBeTruthy();
    // Other tasks carry no such label.
    cleanup();
    render(<BackgroundTasks sessionId="session" tasks={tasks} connected />);
    expect(screen.queryByText(/^Workflow/)).toBeNull();
  });
  it("labels Muse Code's workflows and subagents, and a stopped one as stopped", () => {
    const items = [
      { id: "workflow-run-1", description: "model-chosen generated workflow", kind: "workflow", ambient: false, backgrounded: true, status: "running", summary: "0 of 1 agents done" },
      { id: "subagent-1", description: "responder: Reply PONG", kind: "subagent", ambient: false, backgrounded: true, status: "cancelled", error: "Child task cancelled" },
    ];
    render(<BackgroundTasks sessionId="session" tasks={{ ...tasks, items, liveBackground: [{ id: "workflow-run-1", description: "model-chosen generated workflow", ambient: false }] }} connected />);
    openCompleted();
    expect(screen.getByText("Workflow")).toBeTruthy();
    expect(screen.getByText("model-chosen generated workflow")).toBeTruthy();
    expect(screen.getByText("Subagent")).toBeTruthy();
    expect(screen.getByText("Stopped")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Stop task: model-chosen generated workflow" })).toBeTruthy();
  });
  it("says an Antigravity subagent waits for the person, and offers to stop it alone", () => {
    const items = [
      { id: "child-1", description: "Shell Command Runner", kind: "subagent", ambient: false, backgrounded: true, status: "waitingApproval", summary: "echo hi > sub.txt" },
      { id: "child-2", description: "Command Executor", kind: "subagent", ambient: false, backgrounded: true, status: "waitingApproval" },
    ];
    render(<BackgroundTasks sessionId="session" tasks={{ ...tasks, items, liveBackground: [{ id: "child-1", description: "Shell Command Runner", ambient: false }] }} connected />);
    expect(screen.getByText("Waiting for your approval")).toBeTruthy();
    expect(screen.getByText("echo hi > sub.txt")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Stop task: Shell Command Runner" })).toBeTruthy();
    // One no longer live was only last heard of as waiting: it is under Completed.
    openCompleted();
    expect(screen.getByText("Last reported: Waiting for your approval")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Stop task: Command Executor" })).toBeNull();
  });
  it("sends a subagent the person's own words, at work or after it ended, and says when they were not taken", async () => {
    const items = [
      { id: "child-1", description: "Command Executor", kind: "subagent", ambient: false, backgrounded: true, status: "stopped", acceptsMessages: true },
      { id: "plain", description: "npm test", kind: "local_bash", ambient: false, backgrounded: true, status: "completed" },
    ];
    vi.mocked(callAgentd).mockResolvedValueOnce({ accepted: true }).mockResolvedValueOnce({ accepted: false }).mockRejectedValueOnce(new Error("Antigravity conversation is closed"));
    const view = render(<BackgroundTasks sessionId="session" tasks={{ ...tasks, items, liveBackground: [] }} connected />);
    // Only a task that takes messages is offered one, in its opened row.
    expect(screen.queryByRole("textbox")).toBeNull();
    openCompleted();
    openRow("Command Executor");
    openRow("npm test");
    expect(screen.getAllByRole("textbox")).toHaveLength(1);
    const box = screen.getByRole("textbox", { name: "Message to Command Executor" }) as HTMLInputElement;
    const send = screen.getByRole("button", { name: "Send" }) as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    fireEvent.change(box, { target: { value: "  Run it after all.  " } });
    fireEvent.click(send);
    await screen.findByText("Sent. It takes it up in its own conversation.");
    expect(callAgentd).toHaveBeenCalledWith("task.message", { sessionId: "session", taskId: "child-1", prompt: "Run it after all." });
    expect(box.value).toBe("");
    // Not taken, and refused: the words stay to be sent again.
    fireEvent.change(box, { target: { value: "Again." } });
    fireEvent.click(send);
    expect((await screen.findByRole("alert")).textContent).toBe("The message was not taken.");
    expect(box.value).toBe("Again.");
    fireEvent.click(send);
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("Antigravity conversation is closed"));
    // Nothing is sent to a conversation the desktop is not connected to.
    view.rerender(<BackgroundTasks sessionId="session" tasks={{ ...tasks, items, liveBackground: [] }} connected={false} />);
    expect(screen.queryByRole("textbox")).toBeNull();
  });
  it("lists a prompt Grok Build runs on a schedule, stoppable, with no output to read", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ accepted: true });
    const schedule = { id: "loop:sched-1", description: "Check the deploy", kind: "loop", ambient: false, backgrounded: true, status: "scheduled", summary: "every 5 minutes" };
    const scheduled = { observing: true, items: [schedule], liveBackground: [{ id: "loop:sched-1", description: "Check the deploy", ambient: false }] };
    const { rerender } = render(<BackgroundTasks sessionId="owner" tasks={scheduled} connected />);
    expect(screen.getByText("Scheduled")).toBeTruthy();
    expect(screen.getByText("Runs on schedule")).toBeTruthy();
    expect(screen.getByText("every 5 minutes")).toBeTruthy();
    expect(screen.getByText("1 active in background")).toBeTruthy();
    expect(screen.queryByText("View output")).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Stop task: Check the deploy" })); });
    expect(callAgentd).toHaveBeenCalledWith("task.stop", { sessionId: "owner", taskId: "loop:sched-1" });
    // Reopened from its record, before Grok Build restores it: last known.
    rerender(<BackgroundTasks sessionId="owner" tasks={{ ...scheduled, observing: false, liveBackground: [] }} connected />);
    openCompleted();
    expect(screen.getByText("Last reported: Runs on schedule")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Stop task/ })).toBeNull();
  });
  it("retains completion and unknown future statuses without calling them running", () => {
    render(<BackgroundTasks sessionId="session" tasks={{ ...tasks, liveBackground: [], items: tasks.items.map((task) => ({ ...task, status: "vendor_future_state" })) }} connected />);
    openCompleted();
    expect(screen.getByText("vendor_future_state")).toBeTruthy();
    expect(screen.queryByText("Completed")).toBeNull();
  });
  it("shows observation errors even before a task has been observed", () => {
    render(<BackgroundTasks sessionId="session" tasks={{ observing: false, items: [], liveBackground: [], observationError: "Codex list timed out" }} connected />);
    expect(screen.getByText("Background activity unknown")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("Codex list timed out");
    expect(screen.queryByText("No active background work")).toBeNull();
  });
  it("shows reported command outcomes and uses a stop-specific refusal", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ accepted: false });
    const { rerender } = render(<BackgroundTasks sessionId="session" tasks={tasks} connected />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Stop task: Build" })); });
    expect(screen.getByRole("alert").textContent).toContain("process was no longer running");
    rerender(<BackgroundTasks sessionId="session" tasks={{ ...tasks, liveBackground: [], items: [{ ...tasks.items[0], status: "failed", cwd: "/workspace", exitCode: -1, durationMs: 1200 }] }} connected />);
    // How it ended is on its row, under Completed; the rest when it opens.
    openCompleted();
    expect(screen.getByText("Exit code: -1")).toBeTruthy();
    expect(screen.queryByText("/workspace")).toBeNull();
    openRow("Build");
    expect(screen.getByText("Failed · Exit code: -1 · 1.2 s")).toBeTruthy();
    expect(screen.getByText("/workspace")).toBeTruthy();
    expect(screen.queryByText("Stopped")).toBeNull();
  });
  it("lists one quiet row a task: at work first, a mark and words for how each stands, the rest on opening", () => {
    const items = [
      { id: "lint", description: "Run clippy", kind: "local_bash", ambient: false, backgrounded: true, status: "completed", exitCode: 0, durationMs: 720000, summary: "cargo clippy --workspace" },
      { id: "extract", description: "Extract strings", kind: "local_bash", ambient: false, backgrounded: true, status: "completed", exitCode: 1, durationMs: 3000, summary: "python3 - << 'PY'" },
      { id: "survey", description: "Survey ACP tool kinds", kind: "subagent", ambient: false, backgrounded: true, status: "running", model: "grok-4.5", reasoningEffort: "low" },
    ];
    render(<BackgroundTasks sessionId="session" connected tasks={{ observing: true, items, liveBackground: [{ id: "survey", description: "Survey ACP tool kinds", ambient: false }] }} />);
    openCompleted();
    const rows = [...document.querySelectorAll(".task-row")] as HTMLElement[];
    // The one at work first, a subagent by its model; then the rest, newest first.
    expect(rows.map((row) => row.querySelector("strong")?.textContent)).toEqual(["Survey ACP tool kinds", "Extract strings", "Run clippy"]);
    expect(rows.map((row) => row.className.match(/is-(running|done|failed)/)?.[1])).toEqual(["running", "failed", "done"]);
    expect(rows[0].querySelector(".task-row-line")?.textContent).toBe("grok-4.5 · low");
    expect(rows[0].querySelector(".task-mark.is-subagent")).toBeTruthy();
    // A command in its mono line; how it ended on the right: a failing exit, else how long it took.
    expect(rows[1].querySelector(".task-row-command")?.textContent).toBe("python3 - << 'PY'");
    expect(rows.map((row) => row.querySelector(".task-row-meta")?.textContent)).toEqual(["Live in background", "Exit code: 1", "12 min"]);
    // At work, its controls are in reach; finished, its details wait for a press.
    expect(screen.getByRole("button", { name: "Stop task: Survey ACP tool kinds" })).toBeTruthy();
    expect(rows[2].querySelector(".task-row-body")).toBeNull();
    openRow("Run clippy");
    expect(rows[2].querySelector(".task-row-facts")?.textContent).toBe("Completed · Exit code: 0 · 720.0 s");
  });
  // What finished is folded under Completed, and a quiet button takes it off
  // the list (after Claude's desktop).
  it("keeps what is at hand on top, folds what finished under Completed, and clears that from the list", () => {
    const onClear = vi.fn();
    const items = [
      { id: "old", description: "Old build", kind: "local_bash", ambient: false, status: "completed", exitCode: 0, durationMs: 4000 },
      { id: "audit", description: "Audit the relay", kind: "local_agent", ambient: false, status: "failed" },
      { id: "held", description: "Nightly sweep", kind: "workflow", ambient: false, status: "paused", resumable: true },
      { id: "lint", description: "Lint", kind: "local_bash", ambient: false, status: "completed", exitCode: 1 },
      { id: "watch", description: "Watch files", kind: "local_bash", ambient: false, status: "running" },
    ];
    const list: SessionTasks = { observing: true, items, liveBackground: [{ id: "watch", description: "Watch files", ambient: false }], lastMessage: "Both builds are done." };
    const raised = new Set(["task:audit"]);
    const { rerender } = render(<BackgroundTasks connected onClear={onClear} raised={raised} sessionId="s" tasks={list} />);
    const shown = () => [...document.querySelectorAll(".task-row strong")].map((node) => node.textContent);
    // At work, held for the person, failed and not looked at: on top. The rest is folded.
    expect(shown()).toEqual(["Watch files", "Nightly sweep", "Audit the relay"]);
    const fold = screen.getByRole("button", { name: /^Completed 2/ });
    expect(fold.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(fold);
    expect(shown()).toEqual(["Watch files", "Nightly sweep", "Audit the relay", "Lint", "Old build"]);
    expect(screen.getByText("Both builds are done.")).toBeTruthy();
    // Clear takes the finished and the Agent's word on them; nothing is asked of the service.
    fireEvent.click(screen.getByRole("button", { name: "Clear completed tasks" }));
    expect(onClear).toHaveBeenCalledExactlyOnceWith(["task:lint", "task:old", updateKey("Both builds are done.")]);
    expect(callAgentd).not.toHaveBeenCalled();
    rerender(<BackgroundTasks cleared={new Set(onClear.mock.calls[0][0])} connected onClear={onClear} raised={raised} sessionId="s" tasks={list} />);
    expect(shown()).toEqual(["Watch files", "Nightly sweep", "Audit the relay"]);
    expect(screen.queryByRole("button", { name: /^Completed/ })).toBeNull();
    expect(screen.queryByText("Both builds are done.")).toBeNull();
    expect(screen.queryByRole("button", { name: "Clear completed tasks" })).toBeNull();
    // What finishes next is listed, and a cleared one at work again is on top.
    rerender(<BackgroundTasks cleared={new Set(onClear.mock.calls[0][0])} connected onClear={onClear} raised={raised} sessionId="s"
      tasks={{ ...list, lastMessage: "Lint passes now.", items: [...items, { id: "docs", description: "Build the docs", kind: "local_bash", ambient: false, status: "completed", exitCode: 0 }],
        liveBackground: [...list.liveBackground, { id: "lint", description: "Lint", ambient: false }] }} />);
    expect(shown()).toEqual(["Watch files", "Lint", "Nightly sweep", "Audit the relay"]);
    expect(screen.getByRole("button", { name: /^Completed 1/ })).toBeTruthy();
    expect(screen.getByText("Lint passes now.")).toBeTruthy();
  });
  it("leaves the view empty once everything finished is cleared", () => {
    const list: SessionTasks = { observing: true, liveBackground: [], items: [{ id: "a", description: "Build", kind: "local_bash", ambient: false, status: "completed", exitCode: 0 }] };
    const { container, rerender } = render(<BackgroundTasks connected onClear={vi.fn()} sessionId="s" tasks={list} />);
    expect(screen.getByRole("button", { name: /^Completed 1/ })).toBeTruthy();
    rerender(<BackgroundTasks cleared={new Set(["task:a"])} connected onClear={vi.fn()} sessionId="s" tasks={list} />);
    expect(container.textContent).toBe("");
  });
});
