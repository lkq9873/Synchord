import type { CollaborationRun } from "../../../src/generated/CollaborationRun";
import type { RunChanges } from "../../../src/generated/RunChanges";
import type { RunCheckResult } from "../../../src/generated/RunCheckResult";
import type { PhoneRunSummary, PhoneRunView } from "../../../src/phoneContract";

/**
 * Collaboration runs on the phone. The desktop keeps every run from `run.list` and `run.changed`;
 * only a summary of each crosses to a phone with its state, within the
 * relay's one-message frames, and one run at a time is read whole, its diffs
 * left out (a phone shows which files changed, not the patch) and its
 * longest words cut.
 */

/** Runs a phone's state carries: those at work, then the newest. */
export const PHONE_RUNS = 20;
const TASK_CHARS = 240;
const LIMITS = { task: 8_000, words: 6_000, reason: 2_000, detail: 1_000, output: 4_000, files: 100, findings: 50 };

/** The first `max` characters of a text, never half of a character, and whether any was cut. */
function head(text: string, max: number): [string, boolean] {
  if (text.length <= max) return [text, false];
  let end = max - 1;
  if (/[\uD800-\uDBFF]/.test(text[end - 1] ?? "")) end -= 1;
  return [`${text.slice(0, end)}…`, true];
}

/** The last `max` characters, as a check's output is read. */
function tail(text: string, max: number): [string, boolean] {
  if (text.length <= max) return [text, false];
  let start = text.length - max + 1;
  if (/[\uDC00-\uDFFF]/.test(text[start] ?? "")) start += 1;
  return [`…${text.slice(start)}`, true];
}

export function runSummary(run: CollaborationRun): PhoneRunSummary {
  const kind = run.reviewLoop ? "review" : run.discussion ? "discussion" : "competition";
  const first = run.verdict ? [...run.verdict.ranking].sort((a, b) => a.rank - b.rank)[0]?.memberId : undefined;
  const loop = run.reviewLoop;
  const decided = loop ? [...loop.rounds].reverse().find((round) => round.decision) : undefined;
  const speaking = run.discussion?.activeRequestId ? run.discussion.turns.find((turn) => turn.requestId === run.discussion!.activeRequestId) : undefined;
  return {
    runId: run.runId, kind, task: head(run.task, TASK_CHARS)[0], status: run.status, workspacePath: run.workspacePath, originSessionId: run.originSessionId,
    members: run.members.map((member) => ({ memberId: member.memberId, agent: member.selection.agent, status: member.status, sessionId: member.sessionId })),
    ...(loop ? { review: { reviewer: loop.reviewer.agent, round: loop.rounds.at(-1)?.round ?? 1, maxRounds: loop.maxRounds,
      findingsLeft: decided?.decision?.blockingFindings.length ?? 0, outcome: loop.outcome } } : {}),
    ...(run.discussion ? { discussion: { contributions: run.discussion.turns.filter((turn) => turn.reply !== null).length,
      ...(speaking ? { speakingMemberId: speaking.memberId } : {}) } } : {}),
    ...(first ? { firstMemberId: first } : {}),
    ...(run.adoption ? { adoptedMemberId: run.adoption.memberId } : {}),
    version: run.version, createdAtUnixMs: run.createdAtUnixMs, updatedAtUnixMs: run.updatedAtUnixMs,
  };
}

/** The runs a phone's state carries, discarded ones left out: those at work, then the newest. */
export function phoneRunSummaries(runs: Iterable<PhoneRunSummary>): PhoneRunSummary[] {
  const kept = [...runs].filter((run) => run.status !== "discarded");
  const working = (run: PhoneRunSummary) => run.status === "preparing" || run.status === "running" || run.status === "judging";
  return kept.sort((a, b) => Number(working(b)) - Number(working(a)) || b.updatedAtUnixMs - a.updatedAtUnixMs || a.runId.localeCompare(b.runId)).slice(0, PHONE_RUNS);
}

/** One run for a phone: every fact kept, the patches left out and long words cut. */
export function phoneRun(run: CollaborationRun): PhoneRunView {
  let trimmed = false;
  const words = (text: string, max: number) => { const [kept, cut] = head(text, max); trimmed ||= cut; return kept; };
  const maybe = (text: string | null, max: number) => text === null ? null : words(text, max);
  const changes = (value: RunChanges): RunChanges => {
    const files = value.files.slice(0, LIMITS.files);
    if (value.diff || value.files.length > files.length) trimmed = true;
    return { ...value, files, filesOmitted: value.filesOmitted + value.files.length - files.length, diff: "", diffTruncated: value.diffTruncated || value.diff.length > 0,
      problem: maybe(value.problem, LIMITS.detail) };
  };
  const check = (value: RunCheckResult | null): RunCheckResult | null => {
    if (!value) return null;
    const [stdout, outCut] = tail(value.stdoutTail, LIMITS.output);
    const [stderr, errCut] = tail(value.stderrTail, LIMITS.output);
    trimmed ||= outCut || errCut;
    return { ...value, stdoutTail: stdout, stderrTail: stderr, outputTruncated: value.outputTruncated || outCut || errCut };
  };
  const view: CollaborationRun = {
    ...run,
    task: words(run.task, LIMITS.task),
    detail: maybe(run.detail, LIMITS.detail),
    members: run.members.map((member) => ({ ...member, changes: changes(member.changes), check: check(member.check),
      lastMessage: maybe(member.lastMessage, LIMITS.words), detail: maybe(member.detail, LIMITS.detail) })),
    verdict: run.verdict && { ...run.verdict, rawText: null, detail: maybe(run.verdict.detail, LIMITS.detail),
      ranking: run.verdict.ranking.map((row) => ({ ...row, reason: words(row.reason, LIMITS.reason) })) },
    ...(run.reviewLoop ? { reviewLoop: { ...run.reviewLoop, rounds: run.reviewLoop.rounds.map((round) => ({ ...round, changes: changes(round.changes), check: check(round.check), rawText: null,
      detail: maybe(round.detail, LIMITS.detail),
      decision: round.decision && { summary: words(round.decision.summary, LIMITS.words),
        blockingFindings: round.decision.blockingFindings.slice(0, LIMITS.findings).map((finding) => ({ ...finding, reason: words(finding.reason, LIMITS.reason) })) } })) } } : {}),
    ...(run.discussion ? { discussion: { ...run.discussion, turns: run.discussion.turns.map((turn) => ({ ...turn, message: maybe(turn.message, LIMITS.words),
      reply: maybe(turn.reply, LIMITS.words), replyTruncated: turn.replyTruncated || (turn.reply?.length ?? 0) > LIMITS.words, detail: maybe(turn.detail, LIMITS.detail) })) } } : {}),
    ...(run.gathering ? { gathering: { ...run.gathering, rawText: null, summary: maybe(run.gathering.summary, LIMITS.words), detail: maybe(run.gathering.detail, LIMITS.detail),
      proposedMerge: run.gathering.proposedMerge && { ...run.gathering.proposedMerge, notes: words(run.gathering.proposedMerge.notes, LIMITS.words) } } } : {}),
  };
  // Raw replies are left out whole: what the service read from them is kept.
  if (run.verdict?.rawText || run.gathering?.rawText || run.reviewLoop?.rounds.some((round) => round.rawText)) trimmed = true;
  // Findings beyond the bound are said to be left out.
  if (run.reviewLoop?.rounds.some((round) => (round.decision?.blockingFindings.length ?? 0) > LIMITS.findings)) trimmed = true;
  return { run: view, trimmed };
}
