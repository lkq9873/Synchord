// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { DiscussionView } from "./DiscussionView";
import type { AgentKind } from "./generated/AgentKind";
import type { CollaborationRun } from "./generated/CollaborationRun";
import type { RunDiscussionTurn } from "./generated/RunDiscussionTurn";
import type { RunMember } from "./generated/RunMember";
import type { SpeakDiscussionParams } from "./generated/SpeakDiscussionParams";

afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const NAMES: Record<AgentKind, string> = { codex: "Codex", claude: "Claude Code", grok: "Grok Build", muse: "Muse Code", antigravity: "Antigravity" };
const none = { files: [], filesOmitted: 0, diff: "", diffBytes: 0, diffTruncated: false, tree: null, problem: null };

function member(memberId: string, agent: AgentKind, sessionId: string | null = `s-${memberId}`): RunMember {
  return { memberId, selection: { agent, model: "m", reasoningEffort: null, permissionMode: null }, status: "ready", sessionId, turnId: null, worktreePath: null, check: null, changes: none, lastMessage: null, detail: null };
}

function turn(number: number, memberId: string, reply: string | null, change: Partial<RunDiscussionTurn> = {}): RunDiscussionTurn {
  return { number, requestId: `q${number}`, memberId, sessionId: `s-${memberId}`, turnId: null, status: reply === null ? "running" : "completed",
    sentAfterTurn: 0, sentThroughTurn: number - 1, taskIncluded: number <= 2, delivered: true, message: null, reply, replyTruncated: false, detail: null, ...change };
}

function discussion(turns: RunDiscussionTurn[] = [], activeRequestId: string | null = null, change: Partial<CollaborationRun> = {}): CollaborationRun {
  return { runId: "run", originSessionId: "origin", workspacePath: "/w", task: "Middleware or gateway for rate limits?", status: "running",
    members: [member("d1", "claude"), member("d2", "codex"), member("d3", "muse", null)], checkCommand: null, judge: null, judgeSessionId: null, judgeTurnId: null,
    verdict: null, adoption: null, detail: null, version: 1, createdAtUnixMs: 1, updatedAtUnixMs: 1, discussion: { activeRequestId, turns }, ...change };
}

function view(run: CollaborationRun, connected = true) {
  const operations = { speak: vi.fn(async (_params: SpeakDiscussionParams) => undefined), stop: vi.fn(async (_runId: string, _memberId?: string) => undefined), resume: vi.fn(async (_runId: string) => undefined) };
  const onClose = vi.fn();
  const onOpenConversation = vi.fn();
  const rendered = render(<DiscussionView agentName={(agent) => NAMES[agent]} connected={connected} onClose={onClose} onOpenConversation={onOpenConversation} operations={operations} run={run} />);
  return { ...rendered, operations, onClose, onOpenConversation };
}

const speakTo = (name: string) => screen.getByRole("radio", { name });

describe("a discussion held in the middle", () => {
  it("reads like a conversation of several: the task, the person's lines, and each reply under its name", () => {
    view(discussion([
      turn(1, "d1", "Middleware: per-user limits, easy to test."),
      turn(2, "d2", "The gateway is less work, but it cannot see who the user is.", { message: "What about several instances?" }),
    ]));
    expect(screen.getByText("Discussion: Middleware or gateway for rate limits?")).toBeTruthy();
    const items = [...document.querySelectorAll(".discussion-turns > li")].map((item) => item.textContent);
    expect(items).toEqual([
      "Middleware or gateway for rate limits?",
      "Claude CodeMiddleware: per-user limits, easy to test.",
      "What about several instances?",
      "CodexThe gateway is less work, but it cannot see who the user is.",
    ]);
  });

  it("offers first the member who has spoken least lately, and has the chosen one speak with the person's line", async () => {
    const { operations } = view(discussion([turn(1, "d1", "Middleware."), turn(2, "d2", "Gateway.")]));
    // Muse Code has not spoken yet.
    expect(speakTo("Muse Code").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(speakTo("Claude Code"));
    fireEvent.change(screen.getByRole("textbox", { name: "Add a line if you like (optional)" }), { target: { value: "  Think of several instances.  " } });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Speak" })); });
    expect(operations.speak).toHaveBeenCalledWith({ runId: "run", memberId: "d1", requestId: expect.stringMatching(/^[0-9a-f-]{36}$/), message: "Think of several instances." });
    // Sent, the line is cleared.
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("");
  });

  it("speaks with no line at all, on Enter, but not on an input method's Enter", async () => {
    const { operations } = view(discussion());
    const box = screen.getByRole("textbox");
    fireEvent.keyDown(box, { key: "Enter", isComposing: true });
    expect(operations.speak).not.toHaveBeenCalled();
    await act(async () => { fireEvent.keyDown(box, { key: "Enter" }); });
    expect(operations.speak).toHaveBeenCalledWith(expect.objectContaining({ memberId: "d1", message: null }));
  });

  it("sends a press again under the same identity when its answer was lost", async () => {
    const { operations } = view(discussion());
    operations.speak.mockRejectedValueOnce(new Error("remote RPC error -32603: The connection closed."));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Speak" })); });
    expect(screen.getByRole("alert").textContent).toContain("It did not go through");
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Speak" })); });
    const [first, second] = operations.speak.mock.calls.map(([params]) => params.requestId);
    expect(second).toBe(first);
  });

  it("waits while one speaks, says who is thinking, and stops that one alone", async () => {
    const { operations } = view(discussion([turn(1, "d1", "Middleware."), turn(2, "d2", null)], "q2"));
    // Under its name, the member at work says it is thinking.
    expect(screen.getByRole("status").closest(".discussion-member")?.textContent).toBe("CodexThinking…");
    expect((speakTo("Muse Code") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "Speak" })).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Stop" })); });
    expect(operations.stop).toHaveBeenCalledWith("run", "d2");
  });

  it("says when it has stopped, and resumes it", async () => {
    const { operations } = view(discussion([turn(1, "d1", null, { status: "interrupted", detail: null })], null, { status: "interrupted" }));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(screen.getByText("Interrupted")).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Resume" })); });
    expect(operations.resume).toHaveBeenCalledWith("run");
  });

  it("opens a member's own conversation, where a long reply goes on", () => {
    const { onOpenConversation, onClose } = view(discussion([turn(1, "d1", "A long answer…", { replyTruncated: true })]));
    fireEvent.click(screen.getByRole("button", { name: "The reply goes on in its own conversation." }));
    expect(onOpenConversation).toHaveBeenCalledWith("s-d1");
    fireEvent.click(screen.getByRole("button", { name: "Open Codex's conversation" }));
    expect(onOpenConversation).toHaveBeenCalledWith("s-d2");
    // Muse Code has no conversation until it is first chosen.
    expect((screen.getByRole("button", { name: "Open Muse Code's conversation" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Back to the conversation" }));
    expect(onClose).toHaveBeenCalled();
  });
});
