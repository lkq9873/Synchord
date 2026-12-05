import { afterEach, describe, expect, it, vi } from "vitest";
import { AgentdRpcError, type AgentdObservation } from "../agentdBridge";
import type { CollaborationRun } from "../../../src/generated/CollaborationRun";
import type { RunMember } from "../../../src/generated/RunMember";
import { PhoneReadModel } from "./readModel";
import { PHONE_RUNS, phoneRun, phoneRunSummaries, runSummary } from "./runs";
import { gatewayFixture, http, rpc } from "./testOperations";

const none = { files: [], filesOmitted: 0, diff: "", diffBytes: 0, diffTruncated: false, tree: null, problem: null };

function member(memberId: string, agent: RunMember["selection"]["agent"], status: RunMember["status"] = "completed", change: Partial<RunMember> = {}): RunMember {
  return { memberId, selection: { agent, model: "m", reasoningEffort: null, permissionMode: null }, status, sessionId: `s-${memberId}`, turnId: null, worktreePath: null,
    check: null, changes: none, lastMessage: null, detail: null, ...change };
}

function run(runId: string, change: Partial<CollaborationRun> = {}): CollaborationRun {
  return { runId, originSessionId: "session", workspacePath: "/w", task: "Limit the login endpoint", status: "completed",
    members: [member("a", "codex"), member("b", "claude")], checkCommand: null, judge: null, judgeSessionId: null, judgeTurnId: null,
    verdict: null, adoption: null, detail: null, version: 1, createdAtUnixMs: 1, updatedAtUnixMs: 1, ...change };
}

describe("a run as a phone is given it", () => {
  it("sums each kind up: members, the first ranked, a review's round, a discussion's speaker", () => {
    const ranked = runSummary(run("c", { verdict: { source: "judge", rawText: "long", detail: null, ranking: [{ memberId: "b", rank: 1, reason: "Covers both." }, { memberId: "a", rank: 2, reason: "" }] },
      adoption: { memberId: "b", merge: { changed: [], conflicts: [] }, adoptedAtUnixMs: 2 } as never }));
    expect(ranked).toMatchObject({ runId: "c", kind: "competition", firstMemberId: "b", adoptedMemberId: "b",
      members: [{ memberId: "a", agent: "codex", status: "completed", sessionId: "s-a" }, { memberId: "b", agent: "claude", status: "completed", sessionId: "s-b" }] });
    const review = runSummary(run("r", { members: [member("i", "codex")], reviewLoop: { reviewer: { agent: "claude", model: "opus", reasoningEffort: null, permissionMode: null }, maxRounds: 3, outcome: null,
      rounds: [{ round: 1, status: "reviewed", implementationTurnId: null, reviewerSessionId: null, reviewTurnId: null, check: null, changes: none, rawText: null, detail: null,
        decision: { summary: "", blockingFindings: [{ file: "a.ts", line: 1, reason: "why" }] } }] } }));
    expect(review.review).toEqual({ reviewer: "claude", round: 1, maxRounds: 3, findingsLeft: 1, outcome: null });
    const talk = runSummary(run("d", { status: "running", discussion: { activeRequestId: "q2", turns: [
      { number: 1, requestId: "q1", memberId: "a", sessionId: "s-a", turnId: null, status: "completed", sentAfterTurn: 0, sentThroughTurn: 0, taskIncluded: true, delivered: true, message: null, reply: "One.", replyTruncated: false, detail: null },
      { number: 2, requestId: "q2", memberId: "b", sessionId: "s-b", turnId: null, status: "running", sentAfterTurn: 0, sentThroughTurn: 1, taskIncluded: true, delivered: true, message: null, reply: null, replyTruncated: false, detail: null },
    ] } }));
    expect(talk).toMatchObject({ kind: "discussion", discussion: { contributions: 1, speakingMemberId: "b" } });
    expect(runSummary(run("t", { task: "x".repeat(1000) })).task).toHaveLength(240);
  });

  it("carries those at work first, then the newest, at most a screenful, and none discarded", () => {
    const many = Array.from({ length: 30 }, (_, index) => runSummary(run(`r${index}`, { updatedAtUnixMs: index })));
    const shown = phoneRunSummaries([...many, runSummary(run("working", { status: "running", updatedAtUnixMs: 0 })), runSummary(run("gone", { status: "discarded", updatedAtUnixMs: 99 }))]);
    expect(shown).toHaveLength(PHONE_RUNS);
    expect(shown.map((item) => item.runId).slice(0, 3)).toEqual(["working", "r29", "r28"]);
    expect(shown.some((item) => item.runId === "gone")).toBe(false);
  });

  it("reads one run whole but for its patches, its longest words cut and said to be", () => {
    const long = "y".repeat(7000);
    const view = phoneRun(run("c", { members: [member("a", "codex", "completed", { lastMessage: long, changes: { ...none, files: [{ path: "a.ts", status: "M", added: 3, removed: 1 } as never], diff: "diff --git a/a.ts b/a.ts", diffBytes: 24 },
      check: { status: "passed", exitCode: 0, stdoutTail: "z".repeat(5000), stderrTail: "", outputBytes: 5000, outputTruncated: false, elapsedMs: 1 } })],
      verdict: { source: "judge", rawText: "raw", detail: null, ranking: [{ memberId: "a", rank: 1, reason: "Fine." }] } }));
    const kept = view.run.members[0];
    expect(view.trimmed).toBe(true);
    expect(kept.changes).toMatchObject({ files: [{ path: "a.ts", added: 3, removed: 1 }], diff: "", diffTruncated: true });
    expect(kept.lastMessage).toHaveLength(6000);
    expect(kept.check).toMatchObject({ outputTruncated: true });
    expect(kept.check!.stdoutTail).toHaveLength(4000);
    expect(view.run.verdict).toMatchObject({ rawText: null, ranking: [{ memberId: "a", rank: 1, reason: "Fine." }] });
    // A short run comes whole, said not to be cut.
    expect(phoneRun(run("s")).trimmed).toBe(false);
  });
});

describe("runs in the phone's state", () => {
  const models: PhoneReadModel[] = [];
  afterEach(() => { for (const model of models.splice(0)) model.dispose(); });

  function model(answer: (method: string, params: any) => unknown) {
    const listeners = new Set<(event: AgentdObservation) => void>();
    const source = {
      connectionId: "connection",
      observe(listener: (event: AgentdObservation) => void) { listeners.add(listener); listener({ kind: "connection", connectionId: "connection" }); return () => listeners.delete(listener); },
      async call(method: string, params: unknown) { const value = answer(method, params); if (value instanceof Error) throw value; return value; },
    };
    const read = new PhoneReadModel(() => ({ connected: true, connectionId: "connection" }), source as never);
    models.push(read);
    read.start();
    const notify = (method: string, params: unknown) => { for (const listener of listeners) listener({ kind: "notification", connectionId: "connection", method, params }); };
    return { read, notify };
  }
  const answers = (runs: CollaborationRun[]) => (method: string, params: any) => method === "session.list" ? { projects: [], sessions: [] }
    : method === "run.list" ? { runs } : method === "run.get" ? { run: runs.find((item) => item.runId === params.runId) } : {};

  it("reads every run once connected and keeps each one's summary as it changes", async () => {
    const { read, notify } = model(answers([run("one", { status: "running" })]));
    await vi.waitFor(() => expect(read.state().runs?.observing).toBe(true));
    expect(read.state().runs!.runs.map((item) => [item.runId, item.status])).toEqual([["one", "running"]]);
    notify("run.changed", { run: run("one", { status: "completed", version: 2 }) });
    expect(read.state().runs!.runs[0].status).toBe("completed");
    // An older version that arrives late changes nothing.
    notify("run.changed", { run: run("one", { status: "running", version: 1 }) });
    expect(read.state().runs!.runs[0].status).toBe("completed");
    expect((await read.run("one")).run.runId).toBe("one");
    // Deleted on the desktop: the phone's list loses it.
    notify("run.deleted", { runId: "one", version: 3 });
    expect(read.state().runs!.runs).toEqual([]);
  });

  it("says a service without runs has none, rather than an empty list it never read", async () => {
    const { read } = model((method) => method === "session.list" ? { projects: [], sessions: [] } : method === "run.list" ? new AgentdRpcError(-32601, "Method not found") : {});
    await vi.waitFor(() => expect(read.state().runs?.unavailableReason).toBe("The installed service has no collaboration runs."));
    expect(read.state().runs!.observing).toBe(false);
  });
});

describe("a run's presses from the phone", () => {
  const closers: Array<() => Promise<void>> = [];
  afterEach(async () => { for (const close of closers.splice(0)) await close(); });

  it("reads one run and passes a stop, an adoption and a speaker to the service, answered with the run's version", async () => {
    const f = await gatewayFixture(); closers.push(f.close);
    const kept = run("run-1", { status: "running", version: 4 });
    f.service.override((method, params) => method === "run.get" ? { run: kept }
      : method.startsWith("run.") && method !== "run.list" ? { run: { ...kept, version: 5, status: method === "run.stop" ? "stopped" : kept.status } } : undefined);
    expect((await http(f, "bootstrap")).json.features).toContain("runs");
    const read = await rpc(f, "run.read", { runId: "run-1" });
    expect(read.json.result).toMatchObject({ run: { runId: "run-1", version: 4 }, trimmed: false });
    const stopped = await rpc(f, "run.stop", { runId: "run-1" });
    expect(stopped.json.result).toEqual({ runId: "run-1", version: 5, status: "stopped" });
    expect(f.service.sent.find((frame) => frame.method === "run.stop")?.params).toEqual({ runId: "run-1", memberId: null });
    await rpc(f, "run.adopt", { runId: "run-1", memberId: "b" });
    expect(f.service.sent.find((frame) => frame.method === "run.adopt")?.params).toEqual({ runId: "run-1", memberId: "b" });
    const requestId = "6f1c2e2a-1b7c-4d5e-9f00-0a1b2c3d4e5f";
    await rpc(f, "run.speak", { runId: "run-1", memberId: "a", requestId, message: "  " });
    // A blank line is no line: the member speaks on what the others said.
    expect(f.service.sent.find((frame) => frame.method === "run.speak")?.params).toEqual({ runId: "run-1", memberId: "a", requestId, message: null });
  });

  it("refuses a press it cannot read before the service sees it", async () => {
    const f = await gatewayFixture(); closers.push(f.close);
    for (const [method, params] of [["run.adopt", { runId: "run-1" }], ["run.speak", { runId: "run-1", memberId: "a" }], ["run.stop", { runId: "" }],
      ["run.judge", { runId: "run-1", extra: true }], ["run.speak", { runId: "run-1", memberId: "a", requestId: "q", message: "\u0000" }]] as const) {
      expect((await rpc(f, method, params)).json.error?.code, method).toBe(-32602);
    }
    expect(f.service.sent.some((frame) => typeof frame.method === "string" && frame.method.startsWith("run.") && frame.method !== "run.list")).toBe(false);
  });
});
