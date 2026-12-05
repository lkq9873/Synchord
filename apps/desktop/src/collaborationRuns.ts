import { useCallback, useEffect, useState } from "react";

import type { AdoptRunParams } from "./generated/AdoptRunParams";
import type { CollaborationRun } from "./generated/CollaborationRun";
import type { CreateCompetitionParams } from "./generated/CreateCompetitionParams";
import type { CreateDiscussionParams } from "./generated/CreateDiscussionParams";
import type { CreateReviewLoopParams } from "./generated/CreateReviewLoopParams";
import type { DeleteRunResponse } from "./generated/DeleteRunResponse";
import type { DurableProject } from "./generated/DurableProject";
import type { DurableSession } from "./generated/DurableSession";
import type { GatherRunParams } from "./generated/GatherRunParams";
import type { ListRunsResponse } from "./generated/ListRunsResponse";
import type { RunCapabilities } from "./generated/RunCapabilities";
import type { RunChanges } from "./generated/RunChanges";
import type { RunMember } from "./generated/RunMember";
import type { RunDiscussionTurn } from "./generated/RunDiscussionTurn";
import type { RunResponse } from "./generated/RunResponse";
import type { SessionSnapshot } from "./generated/SessionSnapshot";
import type { SpeakDiscussionParams } from "./generated/SpeakDiscussionParams";
import { callAgentd } from "./rpc";
import { listingPath } from "./sidebarSections";
import { projectExtraFolders } from "./workspacePaths";

/**
 * The service's collaboration runs: competitions,
 * review loops and discussions, each an `agentd` record that outlives the
 * window. This module
 * reads them, keeps them current and says what the interface needs of them;
 * it decides nothing the service does.
 */

export type RunKind = "competition" | "review" | "discussion";

export function runKind(run: CollaborationRun): RunKind {
  return run.reviewLoop ? "review" : run.discussion ? "discussion" : "competition";
}

export function isRunActive(run: CollaborationRun): boolean {
  return run.status === "preparing" || run.status === "running" || run.status === "judging";
}

export function isMemberActive(member: RunMember): boolean {
  return member.status === "preparing" || member.status === "running" || member.status === "checking";
}

/** A run as `run.changed` carries it: newer versions replace older ones, never the reverse. */
export function upsertRun(runs: readonly CollaborationRun[], run: CollaborationRun): CollaborationRun[] {
  const known = runs.find((candidate) => candidate.runId === run.runId);
  if (known && known.version > run.version) return runs as CollaborationRun[];
  const rest = runs.filter((candidate) => candidate.runId !== run.runId);
  return [run, ...rest].sort((left, right) => right.createdAtUnixMs - left.createdAtUnixMs);
}

/** Members whose work has ended, of all of them. */
export function memberProgress(run: CollaborationRun): { done: number; total: number } {
  return { done: run.members.filter((member) => !isMemberActive(member)).length, total: run.members.length };
}

export interface RankedMember {
  member: RunMember;
  /** Absent for a member the verdict did not rank. */
  rank?: number;
  /** The judge's words, unchanged; empty when ranked by the checks. */
  reason?: string;
}

/** The members in the verdict's order, ties kept as given; unranked ones last, in their own order. */
export function rankedMembers(run: CollaborationRun): RankedMember[] {
  const ranking = run.verdict?.ranking ?? [];
  const ranked = [...ranking]
    .sort((left, right) => left.rank - right.rank)
    .flatMap((row) => {
      const member = run.members.find((candidate) => candidate.memberId === row.memberId);
      return member ? [{ member, rank: row.rank, reason: row.reason }] : [];
    });
  const rest = run.members.filter((member) => !ranking.some((row) => row.memberId === member.memberId)).map((member) => ({ member }));
  return [...ranked, ...rest];
}

export function changeTotals(changes: RunChanges): { files: number; added: number; removed: number } {
  return {
    files: changes.files.length + changes.filesOmitted,
    added: changes.files.reduce((sum, file) => sum + (file.added ?? 0), 0),
    removed: changes.files.reduce((sum, file) => sum + (file.removed ?? 0), 0),
  };
}

/** A competition can adopt once it has ended and adopted nothing; the service refuses the rest. */
export function canAdopt(run: CollaborationRun): boolean {
  return !isRunActive(run) && run.status !== "discarded" && !run.adoption;
}

/** Discard removes worktrees only once the run has stopped. */
export function canDiscard(run: CollaborationRun): boolean {
  return !isRunActive(run) && run.status !== "discarded";
}

/**
 * Kept below the runs at work and the ended ones still waiting on a choice,
 * folded: a run discarded, or one whose version was
 * adopted, has nothing left to decide.
 */
export function isRunSettled(run: CollaborationRun): boolean {
  return !isRunActive(run) && (run.status === "discarded" || Boolean(run.adoption));
}

/** The review round now under way or last kept. */
export function currentReviewRound(run: CollaborationRun): number {
  return run.reviewLoop?.rounds.at(-1)?.round ?? 1;
}

/** Each kept round as the summary line says it: its blocking findings, or none. */
export function reviewRounds(run: CollaborationRun): { round: number; findings: number | undefined }[] {
  return (run.reviewLoop?.rounds ?? []).map((round) => ({ round: round.round, findings: round.decision ? round.decision.blockingFindings.length : undefined }));
}

/** The blocking findings the last decided round left. */
export function findingsLeft(run: CollaborationRun): number {
  const decided = [...(run.reviewLoop?.rounds ?? [])].reverse().find((round) => round.decision);
  return decided?.decision?.blockingFindings.length ?? 0;
}

/**
 * The runs the chip by a conversation's composer speaks of: those it started
 * (the run keeps its `originSessionId`) that are at work, or ended with
 * something left to adopt.
 */
export function chipRuns(runs: readonly CollaborationRun[], sessionId: string | undefined): CollaborationRun[] {
  if (!sessionId) return [];
  return runs.filter((run) => run.originSessionId === sessionId
    && (isRunActive(run) || run.status === "interrupted" || (run.status === "completed" && !run.adoption)));
}

/** A gathering asked for and not yet answered (the service keeps when it ended). */
export function gatheringInFlight(run: CollaborationRun): boolean {
  return Boolean(run.gathering && run.gathering.gatheredAtUnixMs === null);
}

/**
 * Whether a competition's members can be gathered now (offered once it has ended, by a press): the service refuses a
 * review loop, a run at work, discarded or adopted, and one already gathering.
 */
export function canGather(run: CollaborationRun): boolean {
  return runKind(run) === "competition" && run.members.length >= 2 && !isRunActive(run) && run.status !== "discarded"
    && !run.adoption && !gatheringInFlight(run);
}

/** The contribution a discussion is waiting on, if one is under way. */
export function speakingTurn(run: CollaborationRun): RunDiscussionTurn | undefined {
  const active = run.discussion?.activeRequestId;
  return active ? run.discussion?.turns.find((turn) => turn.requestId === active) : undefined;
}

/** A discussion takes the next speaker the person chooses only while it runs and nobody is speaking. */
export function canSpeak(run: CollaborationRun): boolean {
  return Boolean(run.discussion) && run.status === "running" && !run.discussion!.activeRequestId;
}

export type RunRole = "member" | "judge" | "implementer" | "reviewer" | "discussant" | "gatherer";

/** What a conversation is to a run, for the list beside its title. */
export function runRole(sessionId: string, runs: readonly CollaborationRun[]): RunRole | undefined {
  for (const run of runs) {
    if (run.judgeSessionId === sessionId) return "judge";
    if (run.gathering?.gathererSessionId === sessionId) return "gatherer";
    if (run.reviewLoop?.rounds.some((round) => round.reviewerSessionId === sessionId)) return "reviewer";
    if (run.members.some((member) => member.sessionId === sessionId)) return run.reviewLoop ? "implementer" : run.discussion ? "discussant" : "member";
  }
  return undefined;
}

/** Every conversation a run has started, to know when the list must be read again. */
export function runSessionIds(run: CollaborationRun): string[] {
  return [
    ...run.members.flatMap((member) => member.sessionId ? [member.sessionId] : []),
    ...(run.judgeSessionId ? [run.judgeSessionId] : []),
    ...(run.reviewLoop?.rounds.flatMap((round) => round.reviewerSessionId ? [round.reviewerSessionId] : []) ?? []),
    ...(run.gathering?.gathererSessionId ? [run.gathering.gathererSessionId] : []),
  ];
}

/**
 * The folders whose runs belong beside a conversation: the one it runs in,
 * and every folder of the project it is listed under and of the project it
 * was opened in. A member's, judge's or gatherer's conversation runs in a
 * folder of the run's own, which no project names, under the project the run
 * was started in.
 */
export function runFolders(snapshot: Pick<SessionSnapshot, "workspacePath" | "workspaceRoot">, saved: DurableSession | undefined, projects: readonly DurableProject[]): string[] {
  const listed = saved && listingPath(saved, projects);
  const owners = projects.filter((project) => project.workspaceRoot === snapshot.workspaceRoot || project.workspacePath === listed);
  return [...new Set([snapshot.workspacePath, ...owners.flatMap((project) => [project.workspacePath, ...projectExtraFolders(project)])])];
}

/**
 * The runs the Collaboration tab shows beside a conversation: those of its
 * project's folders, and every run it started or takes part in. Matched on
 * the folder it runs in alone, a competition's own members and judge showed
 * "no collaboration in this project" while it ran (checklist 00.27).
 */
export function runsInView(runs: readonly CollaborationRun[], sessionId: string, folders: readonly string[]): CollaborationRun[] {
  return runs.filter((run) => folders.includes(run.workspacePath) || run.originSessionId === sessionId || runSessionIds(run).includes(sessionId));
}

/**
 * Every run the service keeps, read when the desktop connects and kept
 * current by `run.changed` and by the answers to the requests made here.
 */
export function useCollaborationRuns(connected: boolean) {
  const [runs, setRuns] = useState<CollaborationRun[]>([]);
  const [capabilities, setCapabilities] = useState<RunCapabilities>();
  useEffect(() => {
    setRuns([]);
    setCapabilities(undefined);
    if (!connected) return;
    let current = true;
    // A service from before runs answers with an unknown method: none.
    callAgentd<ListRunsResponse>("run.list", { workspacePath: null }).then(
      (listed) => { if (current) setRuns((known) => listed.runs.reduce(upsertRun, known)); },
      () => undefined,
    );
    callAgentd<RunCapabilities>("run.capabilities", {}).then(
      (answer) => { if (current) setCapabilities(answer); },
      () => undefined,
    );
    return () => { current = false; };
  }, [connected]);
  const apply = useCallback((run: CollaborationRun) => setRuns((known) => upsertRun(known, run)), []);
  const answer = useCallback(async (method: string, params: unknown) => {
    const response = await callAgentd<RunResponse>(method, params);
    apply(response.run);
    return response.run;
  }, [apply]);
  const createCompetition = useCallback((params: CreateCompetitionParams) => answer("run.createCompetition", params), [answer]);
  const createReviewLoop = useCallback((params: CreateReviewLoopParams) => answer("run.createReviewLoop", params), [answer]);
  const createDiscussion = useCallback((params: CreateDiscussionParams) => answer("run.createDiscussion", params), [answer]);
  const speak = useCallback((params: SpeakDiscussionParams) => answer("run.speak", params), [answer]);
  const gather = useCallback((params: GatherRunParams) => answer("run.gather", params), [answer]);
  const stop = useCallback((runId: string, memberId?: string) => answer("run.stop", { runId, memberId: memberId ?? null }), [answer]);
  const judge = useCallback((runId: string) => answer("run.judge", { runId }), [answer]);
  const resume = useCallback((runId: string) => answer("run.resume", { runId }), [answer]);
  const retryReview = useCallback((runId: string) => answer("run.retryReview", { runId }), [answer]);
  const adopt = useCallback((params: AdoptRunParams) => answer("run.adopt", params), [answer]);
  const discard = useCallback((runId: string) => answer("run.discard", { runId }), [answer]);
  /** A run deleted here or elsewhere (`run.deleted`) leaves the list. */
  const remove = useCallback((runId: string) => setRuns((known) => known.filter((run) => run.runId !== runId)), []);
  /** Deletes an ended run with its worktrees and its own conversations; what is left is the service's to say. */
  const deleteRun = useCallback(async (runId: string) => {
    const response = await callAgentd<DeleteRunResponse>("run.delete", { runId });
    if (response.deleted) remove(runId);
    else if (response.run) apply(response.run);
    return response;
  }, [apply, remove]);
  return { runs, capabilities, apply, remove, createCompetition, createReviewLoop, createDiscussion, speak, gather, stop, judge, resume, retryReview, adopt, discard, deleteRun };
}

export type CollaborationRuns = ReturnType<typeof useCollaborationRuns>;
