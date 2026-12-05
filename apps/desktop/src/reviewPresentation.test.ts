import { describe, expect, it } from "vitest";

import type { Review } from "./generated/Review";
import { PREPARED_EVIDENCE_STALE, evidenceCounts, formatBytes, latestRound, reviewsOf, roundActive, rpcFailure, splitReviewRequest, upsertReview } from "./reviewPresentation";
import { reviewTextFor } from "./reviewText";

function review(id: string, implementer: string, reviewer: string, created: number): Review {
  return {
    reviewId: id, implementerSessionId: implementer, implementerAgent: "codex", reviewerSessionId: reviewer, reviewerAgent: "claude",
    workspacePath: "/work", createdAtUnixMs: created,
    rounds: [{ round: 1, status: "reviewing", brief: "Look.", evidence: { revision: { repository: true }, files: [], filesOmitted: 0, diffBytes: 0, diffOmittedBytes: 0, checks: [], turns: 0 }, requestedAtUnixMs: created }],
  };
}

describe("cross-Agent review presentation", () => {
  it("shows the brief as the user's words and folds what Synchord added", () => {
    const prompt = "Check two().\n\n---\nSynchord review request · round 1\n\nYou are reviewing…";
    expect(splitReviewRequest(prompt)).toEqual({ brief: "Check two().", evidence: "---\nSynchord review request · round 1\n\nYou are reviewing…" });
    expect(splitReviewRequest("Just words.\n\n---\nnot ours")).toEqual({ brief: "Just words.\n\n---\nnot ours" });
  });

  it("finds a conversation's reviews from either side, newest first", () => {
    const reviews = [review("r1", "a", "b", 1), review("r2", "a", "c", 2), review("r3", "b", "a", 3)];
    expect(reviewsOf(reviews, "a").implementer.map((entry) => entry.reviewId)).toEqual(["r2", "r1"]);
    expect(reviewsOf(reviews, "a").reviewer.map((entry) => entry.reviewId)).toEqual(["r3"]);
    expect(reviewsOf(reviews, "b")).toEqual({ implementer: [reviews[2]], reviewer: [reviews[0]] });
    expect(reviewsOf(reviews, undefined)).toEqual({ implementer: [], reviewer: [] });
  });

  it("replaces a review the service sent again and adds a new one", () => {
    const first = review("r1", "a", "b", 1);
    const settled = { ...first, rounds: [{ ...first.rounds[0], status: "findings_ready" as const }] };
    expect(upsertReview([first], settled)).toEqual([settled]);
    expect(upsertReview([first], review("r2", "a", "b", 2)).map((entry) => entry.reviewId)).toEqual(["r1", "r2"]);
    expect(latestRound(settled)?.status).toBe("findings_ready");
    expect(roundActive("reviewing")).toBe(true);
    expect(roundActive("findings_ready")).toBe(false);
  });

  it("counts the evidence's files, lines and checks by outcome", () => {
    expect(evidenceCounts({
      revision: { repository: true }, filesOmitted: 2, diffBytes: 0, diffOmittedBytes: 0, turns: 1,
      files: [{ path: "a", status: "M", added: 3, removed: 1 }, { path: "b.png", status: "A" }],
      checks: [{ command: "cargo test", outcome: "passed", exitCode: 0 }, { command: "npm test", outcome: "failed", exitCode: 1 }, { command: "cargo clippy", outcome: "completed" }],
    })).toEqual({ files: 4, added: 3, removed: 1, passed: 1, failed: 1, other: 1 });
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(4096)).toBe("4 KiB");
  });

  it("reads the code of an RPC failure", () => {
    expect(rpcFailure(`remote RPC error ${PREPARED_EVIDENCE_STALE}: The workspace changed.`)).toEqual({ code: PREPARED_EVIDENCE_STALE, message: "The workspace changed." });
    expect(rpcFailure("plain")).toEqual({ message: "plain" });
  });

  it("says every status and outcome in every language", () => {
    for (const locale of ["en", "zh-Hans", "ja"] as const) {
      const text = reviewTextFor(locale);
      for (const status of ["requested", "reviewing", "findings_ready", "returned", "failed", "stopped", "interrupted"] as const) expect(text.status[status]).toBeTruthy();
      for (const outcome of ["passed", "failed", "completed", "stopped", "unknown"] as const) expect(text.outcome[outcome]).toBeTruthy();
    }
    expect(reviewTextFor("zh-Hans").checks(2, 1, 0)).toBe("2 项通过 · 1 项失败");
    expect(reviewTextFor("en").checks(0, 0, 0)).toBe("No checks recorded");
  });
});
