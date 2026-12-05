import type { Review } from "./generated/Review";
import type { ReviewEvidence } from "./generated/ReviewEvidence";
import type { ReviewRound } from "./generated/ReviewRound";
import type { ReviewStatus } from "./generated/ReviewStatus";
import type { MarkState } from "./stateMarks";

/**
 * What the reviewer is sent after the user's brief begins after a rule and
 * this line (`review/evidence.rs`); the transcript shows the brief as the
 * user's words and folds the rest.
 */
const REQUEST_START = "\n\n---\nSynchord review request";

export function splitReviewRequest(prompt: string): { brief: string; evidence?: string } {
  const at = prompt.indexOf(REQUEST_START);
  return at < 0 ? { brief: prompt } : { brief: prompt.slice(0, at), evidence: prompt.slice(at + "\n\n".length) };
}

/** The reviews a conversation takes part in, newest first, by its part in them. */
export function reviewsOf(reviews: readonly Review[], sessionId: string | undefined): { implementer: Review[]; reviewer: Review[] } {
  if (!sessionId) return { implementer: [], reviewer: [] };
  const newest = (left: Review, right: Review) => right.createdAtUnixMs - left.createdAtUnixMs;
  return {
    implementer: reviews.filter((review) => review.implementerSessionId === sessionId).sort(newest),
    reviewer: reviews.filter((review) => review.reviewerSessionId === sessionId).sort(newest),
  };
}

export function latestRound(review: Review): ReviewRound | undefined {
  return review.rounds.at(-1);
}

export function roundActive(status: ReviewStatus | undefined): boolean {
  return status === "requested" || status === "reviewing";
}

/** A review as the service sent it replaces what the desktop had of it. */
export function upsertReview(reviews: readonly Review[], review: Review): Review[] {
  const at = reviews.findIndex((known) => known.reviewId === review.reviewId);
  if (at < 0) return [...reviews, review];
  const next = [...reviews];
  next[at] = review;
  return next;
}

export const REVIEW_MARK: Record<ReviewStatus, MarkState> = {
  requested: "waiting",
  reviewing: "running",
  findings_ready: "completed",
  returned: "completed",
  failed: "failed",
  stopped: "cancelled",
  interrupted: "failed",
};

/** A commit or tree id as Git abbreviates it for reading. */
export function shortId(id: string | undefined): string {
  return id ? id.slice(0, 8) : "";
}

/** The numbers the evidence summary shows. */
export function evidenceCounts(evidence: ReviewEvidence): {
  files: number;
  added: number;
  removed: number;
  passed: number;
  failed: number;
  other: number;
} {
  const files = evidence.files.length + evidence.filesOmitted;
  const added = evidence.files.reduce((sum, file) => sum + (file.added ?? 0), 0);
  const removed = evidence.files.reduce((sum, file) => sum + (file.removed ?? 0), 0);
  const passed = evidence.checks.filter((check) => check.outcome === "passed").length;
  const failed = evidence.checks.filter((check) => check.outcome === "failed").length;
  return { files, added, removed, passed, failed, other: evidence.checks.length - passed - failed };
}

/** A byte count as the evidence notes read it. */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

/**
 * The code of an RPC failure: the desktop host hands them over as
 * `remote RPC error <code>: <message>` (see `sessionRecovery.ts`).
 */
export function rpcFailure(message: string): { code?: number; message: string } {
  const match = /^remote RPC error (-?\d+): ([\s\S]*)$/.exec(message);
  return match ? { code: Number(match[1]), message: match[2] } : { message };
}

/** agentd's code for evidence that changed between being shown and sent. */
export const PREPARED_EVIDENCE_STALE = -32041;
/** agentd's code for findings whose revision the work has left. */
export const REVIEW_STALE = -32042;

/** Whether a round may be followed by another: none is under way. */
export function canAskAnotherRound(review: Review): boolean {
  return review.rounds.length > 0 && !review.rounds.some((round) => roundActive(round.status));
}
