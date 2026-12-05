import { useCallback, useEffect, useState } from "react";

import type { ListReviewsResponse } from "./generated/ListReviewsResponse";
import type { NextReviewRoundParams } from "./generated/NextReviewRoundParams";
import type { PrepareReviewResponse } from "./generated/PrepareReviewResponse";
import type { RequestReviewParams } from "./generated/RequestReviewParams";
import type { ReturnReviewParams } from "./generated/ReturnReviewParams";
import type { Review } from "./generated/Review";
import type { ReviewFindings } from "./generated/ReviewFindings";
import type { ReviewResponse } from "./generated/ReviewResponse";
import type { ReviewStaleness } from "./generated/ReviewStaleness";
import { upsertReview } from "./reviewPresentation";
import { callAgentd } from "./rpc";

/**
 * Every cross-Agent review the service keeps (stage 5): read when the desktop
 * connects, then kept current by `review.changed` and by the answers to the
 * requests made here.
 */
export function useReviews(connected: boolean) {
  const [reviews, setReviews] = useState<Review[]>([]);
  useEffect(() => {
    setReviews([]);
    if (!connected) return;
    let current = true;
    // A service from before reviews answers with an unknown method: none.
    callAgentd<ListReviewsResponse>("review.list", {}).then(
      (listed) => { if (current) setReviews(listed.reviews); },
      () => undefined,
    );
    return () => { current = false; };
  }, [connected]);
  const apply = useCallback((review: Review) => setReviews((known) => upsertReview(known, review)), []);
  const prepare = useCallback((sessionId: string, reviewId?: string) => callAgentd<PrepareReviewResponse>("review.prepare", reviewId ? { sessionId, reviewId } : { sessionId }), []);
  const request = useCallback(async (params: RequestReviewParams) => {
    const response = await callAgentd<ReviewResponse>("review.request", params);
    apply(response.review);
    return response.review;
  }, [apply]);
  const stop = useCallback(async (reviewId: string) => {
    const response = await callAgentd<ReviewResponse>("review.stop", { reviewId });
    apply(response.review);
  }, [apply]);
  const findings = useCallback((reviewId: string, round: number) => callAgentd<ReviewFindings>("review.findings", { reviewId, round }), []);
  const returnFindings = useCallback(async (params: ReturnReviewParams) => {
    const response = await callAgentd<ReviewResponse>("review.return", params);
    apply(response.review);
    return response.review;
  }, [apply]);
  const next = useCallback(async (params: NextReviewRoundParams) => {
    const response = await callAgentd<ReviewResponse>("review.next", params);
    apply(response.review);
    return response.review;
  }, [apply]);
  const freshness = useCallback((reviewId: string) => callAgentd<ReviewStaleness>("review.freshness", { reviewId }), []);
  return { reviews, apply, prepare, request, stop, findings, returnFindings, next, freshness };
}
