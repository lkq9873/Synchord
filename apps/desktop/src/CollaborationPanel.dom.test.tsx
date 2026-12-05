// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CollaborationPanel, RunChip } from "./CollaborationPanel";
import type { AgentKind } from "./generated/AgentKind";
import type { CollaborationRun } from "./generated/CollaborationRun";
import type { RunMember } from "./generated/RunMember";
import type { RunReviewRound } from "./generated/RunReviewRound";

afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const NAMES: Record<AgentKind, string> = { codex: "Codex", claude: "Claude Code", grok: "Grok Build", muse: "Muse Code", antigravity: "Antigravity" };
const agentName = (agent: AgentKind) => NAMES[agent];

function changes(files: [string, number, number][]) {
  return { files: files.map(([path, added, removed]) => ({ path, status: "M", added, removed })), filesOmitted: 0,
    diff: files.length ? "diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -1 +1 @@\n-old\n+new" : "", diffBytes: 60, diffTruncated: false, tree: null, problem: null } as RunMember["changes"];
}

function member(memberId: string, agent: AgentKind, status: RunMember["status"], check?: "passed" | "failed", files: [string, number, number][] = [["a.ts", 4, 1]]): RunMember {
  return { memberId, selection: { agent, model: "m", reasoningEffort: null, permissionMode: null }, status, sessionId: `s-${memberId}`, turnId: null, worktreePath: `/wt/${memberId}`,
    check: check ? { status: check, exitCode: check === "passed" ? 0 : 1, stdoutTail: check === "passed" ? "24 passed" : "2 failed", stderrTail: "", outputBytes: 9, outputTruncated: false, elapsedMs: 900 } : null,
    changes: changes(files), lastMessage: "Done.", detail: null };
}

function run(change: Partial<CollaborationRun> = {}): CollaborationRun {
  return { runId: "run", originSessionId: "origin", workspacePath: "/w", task: "Limit the login endpoint", status: "running",
    members: [member("m1", "codex", "completed", "passed"), member("m2", "claude", "running")], checkCommand: { command: "npm test", timeoutSeconds: 600 },
    judge: { agent: "claude", model: "opus", reasoningEffort: null, permissionMode: null }, judgeSessionId: null, judgeTurnId: null, verdict: null, adoption: null, detail: null,
    version: 1, createdAtUnixMs: 1, updatedAtUnixMs: 1, ...change };
}

const judged = (change: Partial<CollaborationRun> = {}) => run({
  status: "completed", members: [member("m1", "codex", "completed", "passed"), member("m2", "claude", "completed", "passed", [["a.ts", 9, 2], ["b.ts", 3, 0]])],
  verdict: { source: "judge", rawText: null, detail: null, ranking: [{ memberId: "m2", rank: 1, reason: "The window covers concurrent requests." }, { memberId: "m1", rank: 2, reason: "Counts live in memory." }] },
  ...change,
});

function round(number: number, findings: number, change: Partial<RunReviewRound> = {}): RunReviewRound {
  return { round: number, status: "reviewed", implementationTurnId: null, reviewerSessionId: `r${number}`, reviewTurnId: null, check: null, changes: changes([]),
    decision: { summary: "", blockingFindings: Array.from({ length: findings }, (_, index) => ({ file: "src/limit.ts", line: index + 1, reason: `Finding ${index + 1}` })) }, rawText: null, detail: null, ...change };
}

function review(change: Partial<CollaborationRun> = {}, loop: Partial<NonNullable<CollaborationRun["reviewLoop"]>> = {}) {
  return run({ judge: null, members: [member("i", "codex", "completed", "passed")], status: "completed",
    reviewLoop: { reviewer: { agent: "claude", model: "opus", reasoningEffort: null, permissionMode: null }, maxRounds: 3, rounds: [round(1, 2), round(2, 0)], outcome: "no_blocking_findings", ...loop }, ...change });
}

const choices = [
  { id: "codex" as const, name: "Codex", models: [{ id: "gpt-a", name: "GPT A" }] },
  { id: "claude" as const, name: "Claude Code", models: [{ id: "opus", name: "Opus" }, { id: "haiku", name: "Haiku" }] },
  { id: "grok" as const, name: "Grok Build", models: [{ id: "grok-4.5", name: "Grok 4.5" }] },
];

function panel(runs: CollaborationRun[], connected = true, elsewhere: CollaborationRun[] = []) {
  const answer = vi.fn(async () => run());
  const operations = { stop: vi.fn(answer), judge: vi.fn(answer), resume: vi.fn(answer), retryReview: vi.fn(answer), adopt: vi.fn(answer), discard: vi.fn(answer), gather: vi.fn(answer) };
  const onOpenConversation = vi.fn();
  const onOpenDiscussion = vi.fn();
  render(<CollaborationPanel agentName={agentName} agents={choices} connected={connected} elsewhere={elsewhere} onOpenConversation={onOpenConversation} onOpenDiscussion={onOpenDiscussion}
    operations={operations} placeName={(path) => path === "/p" ? "playground" : path} readOnlyAgents={["codex", "claude"]} runs={runs} />);
  return { operations, onOpenConversation, onOpenDiscussion };
}

function discussion(change: Partial<CollaborationRun> = {}, turns: NonNullable<CollaborationRun["discussion"]>["turns"] = [], activeRequestId: string | null = null): CollaborationRun {
  return run({ judge: null, checkCommand: null, members: [member("d1", "codex", "ready", undefined, []), member("d2", "claude", "ready", undefined, [])],
    discussion: { activeRequestId, turns }, ...change });
}

function turn(number: number, memberId: string, reply: string | null, change: Partial<NonNullable<CollaborationRun["discussion"]>["turns"][number]> = {}) {
  return { number, requestId: `q${number}`, memberId, sessionId: `s-${memberId}`, turnId: null, status: reply === null ? "running" as const : "completed" as const,
    sentAfterTurn: 0, sentThroughTurn: number - 1, taskIncluded: number <= 2, delivered: true, message: null, reply, replyTruncated: false, detail: null, ...change };
}

const press = async (name: string | RegExp) => { await act(async () => { fireEvent.click(screen.getByRole("button", { name })); }); };

describe("the Collaboration tab", () => {
  it("says how to start one while there is none", () => {
    panel([]);
    expect(screen.getByText(/No collaboration in this project yet/)).toBeTruthy();
  });

  it("shows the runs at work in other projects under their project's name, so none at work is out of sight", async () => {
    const away = run({ runId: "away", workspacePath: "/p" });
    const { operations } = panel([], true, [away]);
    expect(screen.getByText(/No collaboration in this project yet/)).toBeTruthy();
    expect(screen.getByRole("heading", { name: "In progress in playground" })).toBeTruthy();
    await press("Judge now");
    expect(operations.judge).toHaveBeenCalledWith("away");
    // With runs of its own, the line saying there are none goes.
    cleanup();
    panel([judged()], true, [away]);
    expect(screen.queryByText(/No collaboration in this project yet/)).toBeNull();
    expect(screen.getByRole("heading", { name: "Finished" })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "In progress in playground" })).toBeTruthy();
  });

  it("shows a competition at work: how each member stands, and judging now or stopping", async () => {
    const { operations, onOpenConversation } = panel([run()]);
    expect(screen.getByRole("heading", { name: "In progress" })).toBeTruthy();
    expect(screen.getByText("1 / 2 done")).toBeTruthy();
    expect(screen.getByText("Check: npm test · Judge: Claude Code (once all finish)")).toBeTruthy();
    await press("Codex · check passed");
    expect(onOpenConversation).toHaveBeenCalledWith("s-m1");
    expect(screen.getByRole("button", { name: "Claude Code · working" })).toBeTruthy();
    await press("Judge now");
    expect(operations.judge).toHaveBeenCalledWith("run");
    await press("Stop");
    expect(operations.stop).toHaveBeenCalledWith("run");
    // Nothing is pressed while the service is away.
    cleanup();
    panel([run()], false);
    expect((screen.getByRole("button", { name: "Stop" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("stops one member alone while others work on", async () => {
    const { operations } = panel([run({ members: [member("m1", "codex", "running"), member("m2", "claude", "running")] })]);
    await press("Stop Codex");
    expect(operations.stop).toHaveBeenCalledWith("run", "m1");
    // With one member left at work, stopping is the whole run's.
    cleanup();
    panel([run()]);
    expect(screen.queryByRole("button", { name: /^Stop Claude Code/ })).toBeNull();
  });

  it("ranks a judged competition in the judge's order and words, and adopts one once the user confirms", async () => {
    const { operations } = panel([judged()]);
    expect(screen.getByText("Competition · the judge's ranking")).toBeTruthy();
    expect(screen.getByText("Claude Code judged")).toBeTruthy();
    const ranks = screen.getAllByRole("listitem");
    expect(within(ranks[0]).getByText("The window covers concurrent requests.")).toBeTruthy();
    expect(within(ranks[1]).getByText("Counts live in memory.")).toBeTruthy();
    expect(within(ranks[0]).getByText(/^Changed 2 files · \+12 −2/)).toBeTruthy();
    const confirm = vi.spyOn(globalThis, "confirm").mockReturnValue(false);
    await act(async () => { fireEvent.click(within(ranks[0]).getByRole("button", { name: "Adopt this version" })); });
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("Merge Claude Code's version into this folder?"));
    expect(operations.adopt).not.toHaveBeenCalled();
    confirm.mockReturnValue(true);
    await act(async () => { fireEvent.click(within(ranks[1]).getByRole("button", { name: "Adopt" })); });
    expect(operations.adopt).toHaveBeenCalledWith({ runId: "run", memberId: "m1" });
  });

  it("opens a version's changes and what it said", async () => {
    panel([judged()]);
    const first = screen.getAllByRole("listitem")[0];
    await act(async () => { fireEvent.click(within(first).getByRole("button", { name: "View changes" })); });
    expect(first.querySelector(".collab-diff")).toBeTruthy();
    expect(within(first).getByText("Its last message")).toBeTruthy();
    expect(within(first).getByText("Check output")).toBeTruthy();
    await act(async () => { fireEvent.click(within(first).getByRole("button", { name: "Hide changes" })); });
    expect(first.querySelector(".collab-diff")).toBeNull();
  });

  it("says what was adopted, with its conflicts, and then offers only removing the worktrees", async () => {
    const { operations } = panel([judged({ adoption: { memberId: "m2", merge: { changed: ["a.ts", "b.ts"], conflicts: ["b.ts"], unmerged: ["vendor/tool"] }, adoptedAtUnixMs: 2 } as never })]);
    expect(screen.getByRole("status").textContent).toContain("Claude Code's version adopted: 2 files written into this folder.");
    expect(screen.getByText("Conflicts, marked in the files: b.ts")).toBeTruthy();
    expect(screen.getByText("Not written into this folder, left in its worktree: vendor/tool")).toBeTruthy();
    expect(screen.getByText("Adopted")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Adopt/ })).toBeNull();
    vi.spyOn(globalThis, "confirm").mockReturnValue(true);
    await press("Remove the worktrees");
    expect(operations.discard).toHaveBeenCalledWith("run");
  });

  it("resumes an interrupted run, and a refused adoption whose files changed since", async () => {
    const { operations } = panel([run({ status: "interrupted", detail: "agentd restarted while members were at work." })]);
    expect(screen.getByText("agentd restarted while members were at work.")).toBeTruthy();
    await press("Resume");
    expect(operations.resume).toHaveBeenCalledWith("run");
    cleanup();
    const refused = panel([judged()]);
    refused.operations.adopt.mockRejectedValueOnce(new Error("remote RPC error -32003: The member's files changed after its check."));
    vi.spyOn(globalThis, "confirm").mockReturnValue(true);
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
    await press("Adopt this version");
    expect(screen.getByRole("alert").textContent).toBe("It did not go through: The member's files changed after its check.");
    await press("Resume");
    expect(refused.operations.resume).toHaveBeenCalledWith("run");
  });

  it("follows a review loop: its rounds in a line, each round's findings, adopting and reviewing again", async () => {
    const { operations } = panel([review()]);
    expect(screen.getByText("Review · 2 rounds")).toBeTruthy();
    expect(screen.getByText("No blocking findings")).toBeTruthy();
    expect(screen.getByText("Codex implemented, Claude Code reviewed: round 1, 2 findings; round 2 cleared.")).toBeTruthy();
    expect(screen.getByText("Each round")).toBeTruthy();
    expect(screen.getByText("Finding 2")).toBeTruthy();
    vi.spyOn(globalThis, "confirm").mockReturnValue(true);
    await press("Adopt changes");
    expect(operations.adopt).toHaveBeenCalledWith({ runId: "run", memberId: "i" });
    // A review that failed with rounds to spare can be asked again.
    expect(screen.queryByRole("button", { name: "Review again" })).toBeNull();
    cleanup();
    const failed = panel([review({}, { outcome: "failed", rounds: [round(1, 1)] })]);
    await press("Review again");
    expect(failed.operations.retryReview).toHaveBeenCalledWith("run");
  });

  it("says which round a review at work is in, and stops it", async () => {
    const { operations } = panel([review({ status: "running" }, { outcome: null, rounds: [round(1, 2), round(2, 0, { status: "reviewing", decision: null })] })]);
    expect(screen.getByText("Review · up to 3 rounds")).toBeTruthy();
    expect(screen.getByText("Round 2 of 3 · reviewing")).toBeTruthy();
    await press("Stop");
    expect(operations.stop).toHaveBeenCalledWith("run");
  });
});

// Two abandoned runs could not be removed. An ended
// run is deleted with its worktrees and its own conversations, and what has
// nothing left to decide is folded under History.
describe("deleting an ended run", () => {
  function deleting(runs: CollaborationRun[], outcome: Record<string, unknown> = {}) {
    const answer = vi.fn(async () => run());
    const deleteRun = vi.fn(async (runId: string) => ({ runId, deleted: true, deletedSessionIds: [], remaining: [], retained: [], warnings: [], ...outcome }));
    const operations = { stop: answer, judge: answer, resume: answer, retryReview: answer, adopt: answer, discard: answer, gather: answer, deleteRun };
    render(<CollaborationPanel agentName={agentName} connected onOpenConversation={vi.fn()} operations={operations as never} runs={runs} />);
    const history = () => {
      const folded = screen.getByText(/^History/).closest("details")!;
      folded.open = true;
      return folded;
    };
    return { deleteRun, history };
  }

  it("keeps what is settled folded under History, and deletes one once the user confirms", async () => {
    const { deleteRun, history } = deleting([judged({ runId: "to-choose" }), run({ runId: "gone", status: "discarded" })]);
    expect(screen.getByText("History (1)").closest("details")!.open).toBe(false);
    // A competition still waiting on a choice stays in sight, under Finished.
    expect(screen.getByRole("heading", { name: "Finished" }).parentElement!.textContent).toContain("Limit the login endpoint");
    const confirm = vi.spyOn(globalThis, "confirm").mockReturnValue(false);
    await act(async () => { fireEvent.click(within(history()).getByRole("button", { name: "Delete" })); });
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("The conversation you started it from stays"));
    expect(deleteRun).not.toHaveBeenCalled();
    confirm.mockReturnValue(true);
    await act(async () => { fireEvent.click(within(history()).getByRole("button", { name: "Delete" })); });
    expect(deleteRun).toHaveBeenCalledWith("gone");
  });

  it("offers no deletion while a run is at work", () => {
    deleting([run()]);
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
  });

  it("says what is left when a deletion did not finish", async () => {
    const { history } = deleting([run({ runId: "gone", status: "discarded" })], { deleted: false, remaining: [
      { kind: "worktree", id: "m1", path: "/wt/m1", reason: "permission denied" },
      { kind: "run_record", id: "gone", reason: "Retained so deletion can be retried." },
    ] });
    vi.spyOn(globalThis, "confirm").mockReturnValue(true);
    await act(async () => { fireEvent.click(within(history()).getByRole("button", { name: "Delete" })); });
    expect(screen.getByRole("alert").textContent).toContain("2 items are left (permission denied)");
  });
});

describe("gathering an ended competition's versions", () => {
  it("offers it under the ranking, by a press, with a read-only Agent and its model, the judge's first", async () => {
    const { operations } = panel([judged()]);
    const picker = screen.getByRole("combobox", { name: "Who gathers, reading only" }) as HTMLSelectElement;
    // Only the Agents held to reading, each with its models; the judge's Agent and model chosen.
    expect([...picker.options].map((option) => option.textContent)).toEqual(["Codex · GPT A", "Claude Code · Opus", "Claude Code · Haiku"]);
    expect(picker.value).toBe("claude:opus");
    fireEvent.change(picker, { target: { value: "claude:haiku" } });
    await press("Gather");
    expect(operations.gather).toHaveBeenCalledWith({ runId: "run", gatherer: { agent: "claude", model: "haiku", reasoningEffort: null, permissionMode: null } });
  });

  it("shows the gathering under way, then its summary, merge order and notes, and offers gathering again", () => {
    const gathering = { gatherer: { agent: "codex" as const, model: "gpt-a", reasoningEffort: null, permissionMode: null }, gathererSessionId: "g", gathererTurnId: "t",
      summary: null, proposedMerge: null, rawText: null, detail: "Gathering the members' reports and changes.", gatheredAtUnixMs: null };
    panel([judged({ gathering })]);
    expect(screen.getByRole("status").textContent).toBe("Codex is gathering the versions…");
    // Nothing else is asked of it while it gathers.
    expect(screen.queryByRole("button", { name: /^Gather/ })).toBeNull();
    cleanup();
    panel([judged({ gathering: { ...gathering, summary: "Both work; Claude Code's middleware is fuller.", detail: null, gatheredAtUnixMs: 2,
      proposedMerge: { memberIds: ["m2", "m1"], notes: "Both touch src/limit.ts; take m2 first." } } })]);
    expect(screen.getByText("Gathered · Codex")).toBeTruthy();
    expect(screen.getByText("Both work; Claude Code's middleware is fuller.")).toBeTruthy();
    const order = screen.getByText("Suggested merge order:").parentElement!;
    expect([...order.querySelectorAll(".collab-badge")].map((badge) => badge.textContent)).toEqual(["Claude Code", "Codex"]);
    expect(screen.getByText(/Notes: Both touch src\/limit\.ts; take m2 first\. Adopting still takes one version at a time\./)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Gather again" })).toBeTruthy();
  });

  it("says why a gathering did not finish, and offers none once a version is adopted", () => {
    panel([judged({ gathering: { gatherer: { agent: "claude", model: "opus", reasoningEffort: null, permissionMode: null }, gathererSessionId: null, gathererTurnId: null,
      summary: null, proposedMerge: null, rawText: null, detail: "Gathering was interrupted by the service stopping; gather again.", gatheredAtUnixMs: 3 } })]);
    expect(screen.getByText("The gathering did not finish: Gathering was interrupted by the service stopping; gather again.")).toBeTruthy();
    cleanup();
    panel([judged({ adoption: { memberId: "m2", merge: { changed: ["a.ts"], conflicts: [] }, adoptedAtUnixMs: 4 } as never })]);
    expect(screen.queryByRole("combobox", { name: "Who gathers, reading only" })).toBeNull();
  });
});

describe("a discussion's card", () => {
  it("says who speaks or that it waits for the person, and opens the discussion in the middle", async () => {
    const { onOpenDiscussion, operations } = panel([discussion({}, [turn(1, "d1", "Middleware.")])]);
    expect(screen.getByText("Discussion")).toBeTruthy();
    expect(screen.getByText("Your turn to choose who speaks")).toBeTruthy();
    expect(screen.getByText("1 contribution")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open the discussion" }));
    expect(onOpenDiscussion).toHaveBeenCalledWith("run");
    await press("Stop");
    expect(operations.stop).toHaveBeenCalledWith("run");
    cleanup();
    panel([discussion({}, [turn(1, "d1", "Middleware."), turn(2, "d2", null)], "q2")]);
    expect(screen.getByText("Claude Code is speaking")).toBeTruthy();
  });

  it("offers adopting what a member changed once the discussion is stopped", async () => {
    const stopped = discussion({ status: "stopped", members: [member("d1", "codex", "completed", undefined, [["limit.ts", 5, 0]]), member("d2", "claude", "completed", undefined, [])] });
    const confirm = vi.spyOn(globalThis, "confirm").mockReturnValue(true);
    const { operations } = panel([stopped]);
    expect(screen.getByText(/Changed 1 file · \+5 −0/)).toBeTruthy();
    await press("Adopt");
    expect(confirm).toHaveBeenCalled();
    expect(operations.adopt).toHaveBeenCalledWith({ runId: "run", memberId: "d1" });
    expect(screen.getByRole("button", { name: "Resume" })).toBeTruthy();
  });
});

describe("the chip by the composer", () => {
  const chip = (runs: CollaborationRun[]) => {
    const onOpen = vi.fn();
    const view = render(<RunChip onOpen={onOpen} runs={runs} />);
    return { onOpen, text: () => view.container.textContent };
  };

  it("says how the run this conversation started stands, and opens the tab", () => {
    const { onOpen, text } = chip([run()]);
    expect(text()).toBe("Competition · 1/2");
    fireEvent.click(screen.getByRole("button", { name: "Competition · 1/2" }));
    expect(onOpen).toHaveBeenCalled();
    cleanup();
    expect(chip([run({ status: "judging" })]).text()).toBe("Competition · judging");
    cleanup();
    expect(chip([judged()]).text()).toBe("Competition done · to adopt");
    cleanup();
    expect(chip([run({ status: "interrupted" })]).text()).toBe("Competition interrupted");
    cleanup();
    expect(chip([review({ status: "running" }, { outcome: null })]).text()).toBe("Review · round 2");
    cleanup();
    expect(chip([]).text()).toBe("");
  });

  it("says a discussion's state and opens the discussion itself", () => {
    const onOpen = vi.fn();
    const onOpenDiscussion = vi.fn();
    render(<RunChip agentName={agentName} onOpen={onOpen} onOpenDiscussion={onOpenDiscussion} runs={[discussion({}, [turn(1, "d2", null)], "q1")]} />);
    fireEvent.click(screen.getByRole("button", { name: "Discussion · Claude Code speaking" }));
    expect(onOpenDiscussion).toHaveBeenCalledWith("run");
    expect(onOpen).not.toHaveBeenCalled();
  });
});
