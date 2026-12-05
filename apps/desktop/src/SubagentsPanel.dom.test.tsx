// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import { callAgentd } from "./rpc";
import { SubagentsPanel } from "./SubagentsPanel";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const counter = { id: "thread-child-1", parentId: "thread-parent", agentPath: "/root/counter", name: "counter", status: "running", updatedAtUnixMs: 1_790_000_000_000,
  lastMessage: { id: "m1", turnId: "t1", kind: "assistant_message", text: "Counted 42 lines.", contentOmitted: false } };
const reviewer = { id: "thread-child-2", parentId: "thread-child-1", name: "reviewer", status: "idle", lastMessageUnavailableReason: "the newest items held no message" };

function open() {
  render(<LocaleProvider locale="en"><SubagentsPanel agentName="Codex" onOpenReference={vi.fn()} sessionId="s" workspacePath="/projects/alpha" /></LocaleProvider>);
}

/**
 * Codex's subagents (C8): what Codex reports of them now, read-only, and
 * nothing inferred -- idle is not finished, an omitted history says so.
 */
describe("Codex subagents", () => {
  it("lists them by path, then name, with their state and latest message", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ subagents: [counter, reviewer], subagentsOmitted: true });
    open();
    expect(await screen.findByText("/root/counter")).toBeTruthy();
    expect(callAgentd).toHaveBeenCalledWith("session.subagents.list", { sessionId: "s" });
    expect(screen.getByText("Running")).toBeTruthy();
    expect(screen.getByText("Counted 42 lines.")).toBeTruthy();
    // No path: its name; idle stays idle, and a preview it could not read says why.
    expect(screen.getByText("reviewer")).toBeTruthy();
    expect(screen.getByText("Idle")).toBeTruthy();
    expect(screen.getByText("No preview: the newest items held no message")).toBeTruthy();
    expect(screen.getByText("Only the 50 most recently active are shown.")).toBeTruthy();
  });

  // Codex's 2026-10-13 slice: the model and effort a child itself reported,
  // never the parent's or a requested alias; an unreported one says nothing.
  it("says the model and effort a child reported, and nothing where it reported none", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ subagents: [{ ...counter, model: "gpt-6-luna", reasoningEffort: "low" }, reviewer] });
    open();
    expect(await screen.findByText("gpt-6-luna · low")).toBeTruthy();
    expect(screen.getByTitle("The model and reasoning effort the subagent itself reported")).toBeTruthy();
    expect(screen.getAllByText(/ · low$/)).toHaveLength(1);
  });

  it("reads one subagent's history, saying when part of it was left out", async () => {
    vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "session.subagents.list"
      ? { subagents: [counter], subagentsOmitted: false }
      : { subagent: counter, itemsOmitted: true, items: [
        { id: "i1", turnId: "t1", kind: "user_message", text: "Count the lines in src.", contentOmitted: false },
        { id: "i2", turnId: "t1", kind: "tool", text: "wc -l src/*.rs\n42 total", contentOmitted: true },
        { id: "i3", turnId: "t1", kind: "assistant_message", text: "Counted **42** lines.", contentOmitted: false },
      ] });
    open();
    fireEvent.click(await screen.findByRole("button", { name: /\/root\/counter/ }));
    expect(await screen.findByText("Count the lines in src.")).toBeTruthy();
    expect(callAgentd).toHaveBeenCalledWith("session.subagents.read", { sessionId: "s", subagentId: "thread-child-1" });
    expect(screen.getByText(/wc -l src/)).toBeTruthy();
    expect(screen.getByText("42").tagName).toBe("STRONG");
    expect(screen.getByText("Only the most recent part of its history is shown.")).toBeTruthy();
    expect(screen.getByText("Part of this was left out.")).toBeTruthy();
    expect(screen.getByText(/it cannot be written to here/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "All subagents" }));
    expect(await screen.findByText("Counted 42 lines.")).toBeTruthy();
  });

  it("offers a child's own task controls where the Agent names its task, and none otherwise", async () => {
    const worker = { ...counter, id: "agent-7", taskId: "task-7", agentPath: undefined, name: "worker" };
    vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "session.subagents.list" ? { subagents: [worker], subagentsOmitted: false }
      : method === "session.subagents.read" ? { subagent: worker, itemsOmitted: false, items: [] } : { accepted: true });
    const tasks = { observing: true, items: [{ id: "task-7", description: "worker", ambient: false, acceptsMessages: true }], liveBackground: [{ id: "task-7", description: "worker", ambient: false }] };
    const view = (props: object) => <LocaleProvider locale="en"><SubagentsPanel agentName="Muse Code" onOpenReference={vi.fn()} sessionId="s" workspacePath="/projects/alpha" {...props} /></LocaleProvider>;
    const { rerender } = render(view({ tasks, connected: true }));
    fireEvent.click(await screen.findByRole("button", { name: /worker/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Stop task: worker" }));
    await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("task.stop", { sessionId: "s", taskId: "task-7" }));
    const words = screen.getByLabelText<HTMLInputElement>("Message to worker");
    fireEvent.change(words, { target: { value: "Check the tests too." } });
    fireEvent.submit(words.closest("form")!);
    await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("task.message", { sessionId: "s", taskId: "task-7", prompt: "Check the tests too." }));
    expect(screen.getByText(/what you write below goes to it/)).toBeTruthy();
    // Not observed (the conversation is not live): its history only.
    rerender(view({ tasks, connected: false }));
    expect(screen.queryByRole("button", { name: "Stop task: worker" })).toBeNull();
    expect(screen.queryByLabelText("Message to worker")).toBeNull();
    expect(screen.getByText(/it cannot be written to here/)).toBeTruthy();
    // Finished: no Stop, and words only while its task still takes them.
    rerender(view({ tasks: { ...tasks, liveBackground: [] }, connected: true }));
    expect(screen.queryByRole("button", { name: "Stop task: worker" })).toBeNull();
    expect(screen.getByLabelText("Message to worker")).toBeTruthy();
  });

  // A Muse child's interrupt, resume, reopen and close (1.4.8), beside its history.
  it("offers a Muse child's interrupt, resume, reopen and close where its task says each lands", async () => {
    const child = { ...counter, id: "subagent-1", taskId: "subagent-1", agentPath: undefined, name: "child" };
    vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "session.subagents.list" ? { subagents: [child], subagentsOmitted: false }
      : method === "session.subagents.read" ? { subagent: child, itemsOmitted: false, items: [] } : { accepted: true });
    const row = { id: "subagent-1", description: "child", kind: "subagent", ambient: false };
    const view = (props: object) => <LocaleProvider locale="zh-Hans"><SubagentsPanel agentName="Muse Code" onOpenReference={vi.fn()} sessionId="s" workspacePath="/projects/alpha" connected {...props} /></LocaleProvider>;
    const { rerender } = render(view({ tasks: { observing: true, items: [{ ...row, status: "running", pausable: true }], liveBackground: [{ id: "subagent-1", description: "child", ambient: false }] } }));
    fireEvent.click(await screen.findByRole("button", { name: /child/ }));
    fireEvent.click(await screen.findByRole("button", { name: "暂停: child" }));
    await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("task.pause", { sessionId: "s", taskId: "subagent-1" }));
    expect(screen.queryByRole("button", { name: "关闭: child" })).toBeNull();
    rerender(view({ tasks: { observing: true, liveBackground: [], items: [{ ...row, status: "cancelled", resumable: true, closable: true }] } }));
    fireEvent.click(screen.getByRole("button", { name: "恢复: child" }));
    await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("task.resume", { sessionId: "s", taskId: "subagent-1" }));
    rerender(view({ tasks: { observing: true, liveBackground: [], items: [{ ...row, status: "cancelled", retryable: true, closable: true }] } }));
    expect(screen.queryByRole("button", { name: "恢复: child" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "重试: child" }));
    await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("task.retry", { sessionId: "s", taskId: "subagent-1" }));
    fireEvent.click(screen.getByRole("button", { name: "关闭: child" }));
    await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("task.close", { sessionId: "s", taskId: "subagent-1" }));
    // Not observed: none of them.
    rerender(view({ connected: false, tasks: { observing: true, liveBackground: [], items: [{ ...row, status: "cancelled", retryable: true, closable: true }] } }));
    expect(screen.queryByRole("button", { name: /^(关闭|重试|恢复|暂停): child/ })).toBeNull();
  });

  it("gives a fixed reason for a missing preview in the reader's language", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ subagents: [{ ...reviewer, lastMessageUnavailableReason: "The child has not written anything yet" }], subagentsOmitted: false });
    render(<LocaleProvider locale="zh-Hans"><SubagentsPanel agentName="Muse Code" onOpenReference={vi.fn()} sessionId="s" workspacePath="/projects/alpha" /></LocaleProvider>);
    expect(await screen.findByText("没有预览：这个子代理还没有写下任何内容")).toBeTruthy();
  });

  it("says why it could not read them, and tries again on request", async () => {
    vi.mocked(callAgentd).mockRejectedValueOnce(new Error("The conversation's Codex is no longer running."));
    open();
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("no longer running");
    vi.mocked(callAgentd).mockResolvedValue({ subagents: [], subagentsOmitted: false });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Try again" })); });
    await waitFor(() => expect(screen.getByText(/No subagents yet/)).toBeTruthy());
  });
});
