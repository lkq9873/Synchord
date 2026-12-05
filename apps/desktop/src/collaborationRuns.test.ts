import { describe, expect, it } from "vitest";

import { canAdopt, canDiscard, canGather, canSpeak, changeTotals, chipRuns, currentReviewRound, findingsLeft, gatheringInFlight, memberProgress, rankedMembers, reviewRounds, runFolders, runKind, runRole, runSessionIds, runsInView, speakingTurn, upsertRun } from "./collaborationRuns";
import type { CollaborationRun } from "./generated/CollaborationRun";
import type { DurableProject } from "./generated/DurableProject";
import type { DurableSession } from "./generated/DurableSession";
import type { RunMember } from "./generated/RunMember";
import type { RunReviewRound } from "./generated/RunReviewRound";

const none = { files: [], filesOmitted: 0, diff: "", diffBytes: 0, diffTruncated: false, tree: null, problem: null };

function member(memberId: string, status: RunMember["status"], sessionId: string | null = null): RunMember {
  return { memberId, selection: { agent: "codex", model: "gpt", reasoningEffort: null, permissionMode: null }, status, sessionId, turnId: null, worktreePath: null, check: null, changes: none, lastMessage: null, detail: null };
}

function run(runId: string, change: Partial<CollaborationRun> = {}): CollaborationRun {
  return { runId, originSessionId: "origin", workspacePath: "/w", task: "Add a limit", status: "running", members: [member("a", "running"), member("b", "completed")], checkCommand: null,
    judge: null, judgeSessionId: null, judgeTurnId: null, verdict: null, adoption: null, detail: null, version: 1, createdAtUnixMs: 1, updatedAtUnixMs: 1, ...change };
}

function round(number: number, findings?: number, reviewerSessionId: string | null = null): RunReviewRound {
  return { round: number, status: findings === undefined ? "reviewing" : "reviewed", implementationTurnId: null, reviewerSessionId, reviewTurnId: null, check: null, changes: none,
    decision: findings === undefined ? null : { summary: "", blockingFindings: Array.from({ length: findings }, (_, index) => ({ file: "a.rs", line: index, reason: "why" })) }, rawText: null, detail: null };
}

const review = (rounds: RunReviewRound[], change: Partial<CollaborationRun> = {}) => run("r", {
  members: [member("i", "completed", "implementer")],
  reviewLoop: { reviewer: { agent: "claude", model: "opus", reasoningEffort: null, permissionMode: null }, maxRounds: 3, rounds, outcome: null }, ...change,
});

describe("collaboration runs as the interface reads them", () => {
  it("keeps the newest version of each run, newest run first", () => {
    const first = run("one", { createdAtUnixMs: 1 });
    const second = run("two", { createdAtUnixMs: 2 });
    let runs = upsertRun(upsertRun([], first), second);
    expect(runs.map((item) => item.runId)).toEqual(["two", "one"]);
    runs = upsertRun(runs, { ...first, version: 3, status: "completed" });
    expect(runs.find((item) => item.runId === "one")?.status).toBe("completed");
    // A late notification of an older version changes nothing.
    expect(upsertRun(runs, { ...first, version: 2, status: "running" })).toBe(runs);
  });

  it("counts the members whose work has ended", () => {
    expect(memberProgress(run("x", { members: [member("a", "running"), member("b", "checking"), member("c", "completed"), member("d", "failed")] }))).toEqual({ done: 2, total: 4 });
  });

  it("orders members as the verdict ranks them, the unranked last in their own order", () => {
    const ranked = rankedMembers(run("x", {
      members: [member("a", "completed"), member("b", "completed"), member("c", "completed"), member("d", "completed")],
      verdict: { source: "judge", rawText: null, detail: null, ranking: [{ memberId: "c", rank: 2, reason: "second" }, { memberId: "b", rank: 1, reason: "first" }, { memberId: "gone", rank: 3, reason: "" }] },
    }));
    expect(ranked.map((row) => [row.member.memberId, row.rank, row.reason])).toEqual([["b", 1, "first"], ["c", 2, "second"], ["a", undefined, undefined], ["d", undefined, undefined]]);
  });

  it("totals a member's changes, the files left out counted", () => {
    expect(changeTotals({ ...none, filesOmitted: 3, files: [{ path: "a", status: "M", added: 4, removed: 1 }, { path: "b", status: "A", added: 6, removed: 0 }] } as never)).toEqual({ files: 5, added: 10, removed: 1 });
  });

  it("offers adopting once a run has ended with nothing adopted, and discarding until its worktrees are gone", () => {
    expect(canAdopt(run("x", { status: "running" }))).toBe(false);
    expect(canAdopt(run("x", { status: "completed" }))).toBe(true);
    expect(canAdopt(run("x", { status: "completed", adoption: { memberId: "a", merge: { changed: [], conflicts: [] }, adoptedAtUnixMs: 1 } as never }))).toBe(false);
    expect(canAdopt(run("x", { status: "discarded" }))).toBe(false);
    expect(canDiscard(run("x", { status: "judging" }))).toBe(false);
    expect(canDiscard(run("x", { status: "interrupted" }))).toBe(true);
    expect(canDiscard(run("x", { status: "discarded" }))).toBe(false);
  });

  it("follows a review's rounds: the one under way, each one's findings, those left", () => {
    expect(currentReviewRound(review([]))).toBe(1);
    const loop = review([round(1, 3), round(2, 1), round(3)]);
    expect(currentReviewRound(loop)).toBe(3);
    expect(reviewRounds(loop)).toEqual([{ round: 1, findings: 3 }, { round: 2, findings: 1 }, { round: 3, findings: undefined }]);
    // The last decided round says what is left.
    expect(findingsLeft(loop)).toBe(1);
    expect(findingsLeft(review([round(1, 2), round(2, 0)]))).toBe(0);
  });

  it("puts on a conversation's chip only the runs it started that are at work or wait to be adopted", () => {
    const runs = [
      run("working"), run("judging", { status: "judging" }), run("cut", { status: "interrupted" }), run("ready", { status: "completed" }),
      run("taken", { status: "completed", adoption: { memberId: "a", merge: { changed: [], conflicts: [] }, adoptedAtUnixMs: 1 } as never }),
      run("dropped", { status: "discarded" }), run("elsewhere", { originSessionId: "other" }), run("old", { originSessionId: null }),
    ];
    expect(chipRuns(runs, "origin").map((item) => item.runId)).toEqual(["working", "judging", "cut", "ready"]);
    expect(chipRuns(runs, undefined)).toEqual([]);
  });

  it("tells a discussion from a competition and a review, and knows who it waits on", () => {
    const talk = run("d", { discussion: { activeRequestId: "q2", turns: [
      { number: 1, requestId: "q1", memberId: "a", sessionId: "s-a", turnId: null, status: "completed", sentAfterTurn: 0, sentThroughTurn: 0, taskIncluded: true, delivered: true, message: null, reply: "One.", replyTruncated: false, detail: null },
      { number: 2, requestId: "q2", memberId: "b", sessionId: "s-b", turnId: null, status: "running", sentAfterTurn: 0, sentThroughTurn: 1, taskIncluded: true, delivered: true, message: "And?", reply: null, replyTruncated: false, detail: null },
    ] } });
    expect(runKind(talk)).toBe("discussion");
    expect(runKind(review([]))).toBe("review");
    expect(runKind(run("c"))).toBe("competition");
    expect(speakingTurn(talk)?.memberId).toBe("b");
    // One speaker at a time: the next is chosen once nobody is speaking, while it runs.
    expect(canSpeak(talk)).toBe(false);
    expect(canSpeak({ ...talk, discussion: { ...talk.discussion!, activeRequestId: null } })).toBe(true);
    expect(canSpeak({ ...talk, status: "stopped", discussion: { ...talk.discussion!, activeRequestId: null } })).toBe(false);
    expect(runRole("s-b", [{ ...talk, members: [member("a", "completed", "s-a"), member("b", "running", "s-b")] }])).toBe("discussant");
  });

  it("offers gathering an ended competition's versions once, not while it gathers or after an adoption", () => {
    const ended = run("x", { status: "completed" });
    expect(canGather(ended)).toBe(true);
    expect(canGather(run("x", { status: "running" }))).toBe(false);
    expect(canGather(review([], { status: "completed" }))).toBe(false);
    expect(canGather({ ...ended, adoption: { memberId: "a", merge: { changed: [], conflicts: [] }, adoptedAtUnixMs: 1 } as never })).toBe(false);
    const gathering = { gatherer: { agent: "claude" as const, model: "opus", reasoningEffort: null, permissionMode: null }, gathererSessionId: "g", gathererTurnId: null,
      summary: null, proposedMerge: null, rawText: null, detail: null, gatheredAtUnixMs: null };
    expect(gatheringInFlight({ ...ended, gathering })).toBe(true);
    expect(canGather({ ...ended, gathering })).toBe(false);
    // Ended, a gathering can be asked again (another replaces it).
    expect(canGather({ ...ended, gathering: { ...gathering, gatheredAtUnixMs: 2 } })).toBe(true);
    expect(runRole("g", [{ ...ended, gathering }])).toBe("gatherer");
    expect(runSessionIds({ ...ended, gathering })).toContain("g");
  });

  it("says what a conversation is to a run, and knows every conversation a run started", () => {
    const competition = run("c", { members: [member("a", "completed", "s-a"), member("b", "running", null)], judgeSessionId: "s-judge" });
    const loop = review([round(1, 1, "s-reviewer-1"), round(2, undefined, "s-reviewer-2")]);
    const runs = [competition, loop];
    expect(runRole("s-a", runs)).toBe("member");
    expect(runRole("s-judge", runs)).toBe("judge");
    expect(runRole("implementer", runs)).toBe("implementer");
    expect(runRole("s-reviewer-2", runs)).toBe("reviewer");
    expect(runRole("unrelated", runs)).toBeUndefined();
    expect(runSessionIds(competition)).toEqual(["s-a", "s-judge"]);
    expect(runSessionIds(loop)).toEqual(["implementer", "s-reviewer-1", "s-reviewer-2"]);
  });

  it("shows beside a conversation the runs of its project and those it takes part in, wherever it runs (checklist 00.27)", () => {
    const projects = [{ workspaceRoot: "root-p", workspacePath: "/p", folders: ["/p", "/p2"] }, { workspaceRoot: "root-q", workspacePath: "/q" }] as DurableProject[];
    const saved = (sessionId: string, change: Partial<DurableSession> = {}) => ({ sessionId, workspacePath: "/p", workspaceRoot: "root-p", ...change }) as DurableSession;
    // Begun from the start page, a competition has no conversation of its own; its members and judge run in folders of the run's.
    const started = run("started", { originSessionId: null, workspacePath: "/p", members: [member("a", "running", "s-member")], judgeSessionId: "s-judge" });
    const runs = [started, run("second", { originSessionId: null, workspacePath: "/p2" }), run("away", { originSessionId: "s-other", workspacePath: "/q" })];
    const memberFolders = runFolders({ workspacePath: "/state/run-worktrees/started/a", workspaceRoot: "root-p" }, saved("s-member"), projects);
    expect(memberFolders).toEqual(["/state/run-worktrees/started/a", "/p", "/p2"]);
    expect(runsInView(runs, "s-member", memberFolders).map((item) => item.runId)).toEqual(["started", "second"]);
    // A folder no project names still shows the run the conversation judges.
    expect(runsInView(runs, "s-judge", runFolders({ workspacePath: "/state/run-evaluators/started", workspaceRoot: "root-x" }, undefined, projects)).map((item) => item.runId)).toEqual(["started"]);
    // Filed under another project, a conversation sees that project's runs as well as its own folder's.
    expect(runsInView(runs, "s-filed", runFolders({ workspacePath: "/p", workspaceRoot: "root-p" }, saved("s-filed", { projectId: "root-q" }), projects)).map((item) => item.runId)).toEqual(["started", "second", "away"]);
    // Elsewhere, only the run it started.
    expect(runsInView(runs, "s-other", runFolders({ workspacePath: "/z", workspaceRoot: "root-z" }, undefined, projects)).map((item) => item.runId)).toEqual(["away"]);
  });
});
