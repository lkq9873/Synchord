import { useCallback, useEffect, useRef, useState } from "react";

import { AGENT_PRODUCT_NAMES } from "./AgentIdentity";
import { Icon } from "./Icon";
import type { AgentKind } from "./generated/AgentKind";
import type { DurableSession } from "./generated/DurableSession";
import type { Review } from "./generated/Review";
import type { ReviewFindings } from "./generated/ReviewFindings";
import type { ReviewRound } from "./generated/ReviewRound";
import type { ReviewStaleness } from "./generated/ReviewStaleness";
import type { TurnOrigin } from "./generated/TurnOrigin";
import { EvidenceSummary } from "./ReviewRequestDialog";
import { REVIEW_MARK, REVIEW_STALE, canAskAnotherRound, latestRound, reviewsOf, roundActive, rpcFailure } from "./reviewPresentation";
import { useReviewText } from "./reviewText";
import type { RenderAvatar } from "./SessionTeamPanel";
import { StateMark } from "./stateMarks";

/**
 * The Reviews view of the right-hand dock (stage 5): the reviews of this
 * conversation's work, and those it does of another's, each with the other
 * conversation, its rounds, the evidence each was sent with and the
 * reviewer's findings.
 */
export function ReviewPanel({ sessionId, reviews, sessions, connected, agentName, renderAvatar, onOpen, onStop, onReturn, onNextRound, loadFindings, loadFreshness }: {
  sessionId: string;
  reviews: readonly Review[];
  sessions: readonly DurableSession[];
  connected: boolean;
  agentName: (agent: AgentKind) => string;
  renderAvatar?: RenderAvatar;
  onOpen: (sessionId: string) => void;
  onStop: (reviewId: string) => Promise<void>;
  /** Give a finished round's findings back to the implementer; `stale`
   *  returns them although the work has left their revision. */
  onReturn: (review: Review, round: number, note: string, stale: boolean) => Promise<void>;
  /** Ask the same reviewer for another round. */
  onNextRound: (review: Review) => void;
  loadFindings: (reviewId: string, round: number) => Promise<ReviewFindings>;
  loadFreshness: (reviewId: string) => Promise<ReviewStaleness>;
}) {
  const text = useReviewText();
  const mine = reviewsOf(reviews, sessionId);
  const card = (review: Review, side: "implementer" | "reviewer") => <ReviewCard agentName={agentName} connected={connected} key={review.reviewId}
    loadFindings={loadFindings} loadFreshness={loadFreshness} onNextRound={onNextRound} onOpen={onOpen} onReturn={onReturn} onStop={onStop}
    renderAvatar={renderAvatar} review={review} sessions={sessions} side={side} />;
  return <div className="background-view review-view">
    {mine.implementer.length > 0 && <section aria-label={text.ofThis} className="background-section">
      <div className="background-section-heading"><strong>{text.ofThis}</strong></div>
      <ul className="team-member-list">{mine.implementer.map((review) => card(review, "implementer"))}</ul>
    </section>}
    {mine.reviewer.length > 0 && <section aria-label={text.byThis} className="background-section">
      <div className="background-section-heading"><strong>{text.byThis}</strong></div>
      <ul className="team-member-list">{mine.reviewer.map((review) => card(review, "reviewer"))}</ul>
    </section>}
    {mine.implementer.length === 0 && mine.reviewer.length === 0 && <div className="inspector-empty">{text.empty}</div>}
  </div>;
}

/** One review, seen from `side`: the other conversation and the rounds. */
function ReviewCard({ review, side, sessions, connected, agentName, renderAvatar, onOpen, onStop, onReturn, onNextRound, loadFindings, loadFreshness }: {
  review: Review;
  side: "implementer" | "reviewer";
  sessions: readonly DurableSession[];
  connected: boolean;
  agentName: (agent: AgentKind) => string;
  renderAvatar?: RenderAvatar;
  onOpen: (sessionId: string) => void;
  onStop: (reviewId: string) => Promise<void>;
  onReturn: (review: Review, round: number, note: string, stale: boolean) => Promise<void>;
  onNextRound: (review: Review) => void;
  loadFindings: (reviewId: string, round: number) => Promise<ReviewFindings>;
  loadFreshness: (reviewId: string) => Promise<ReviewStaleness>;
}) {
  const text = useReviewText();
  const [stopping, setStopping] = useState(false);
  const otherId = side === "implementer" ? review.reviewerSessionId : review.implementerSessionId;
  const otherAgent = side === "implementer" ? review.reviewerAgent : review.implementerAgent;
  const other = sessions.find((session) => session.sessionId === otherId);
  const implementer = sessions.find((session) => session.sessionId === review.implementerSessionId);
  const latest = latestRound(review);
  const active = roundActive(latest?.status);
  const earlier = review.rounds.slice(0, -1).reverse();
  const facts = [agentName(otherAgent), latest ? text.round(latest.round) : undefined, latest ? text.status[latest.status] : undefined, latest?.detail].filter(Boolean).join(" · ");

  async function stop() {
    setStopping(true);
    try {
      await onStop(review.reviewId);
    } finally {
      setStopping(false);
    }
  }

  return <li className={`team-member review-card is-${latest?.status ?? "requested"}`}>
    <div className="team-member-row">
      {latest && <span className="session-team-mark" title={text.status[latest.status]}><StateMark state={REVIEW_MARK[latest.status]} /></span>}
      {renderAvatar?.(otherAgent, 18)}
      <span className="team-member-heading">
        <strong title={other?.title}>{other ? other.title || agentName(otherAgent) : text.gone}</strong>
        <small title={facts}>{facts}</small>
      </span>
      <span className="session-team-actions">
        {other && <button className="button ghost compact" onClick={() => onOpen(otherId)} title={side === "implementer" ? text.openReviewer : text.openImplementer} type="button">{text.open}</button>}
        {active && side === "implementer" && <button className="button ghost compact" disabled={!connected || stopping} onClick={() => void stop()} type="button">{stopping ? text.stopping : text.stop}</button>}
        {!active && implementer && sessions.some((session) => session.sessionId === review.reviewerSessionId) && canAskAnotherRound(review)
          && <button className="button ghost compact" disabled={!connected} onClick={() => onNextRound(review)} type="button">{text.nextRound}</button>}
      </span>
    </div>
    {latest && <RoundDetail loadFindings={loadFindings} reviewId={review.reviewId} round={latest} />}
    {latest?.status === "findings_ready" && implementer && <ReturnFindings connected={connected} key={latest.round}
      loadFreshness={() => loadFreshness(review.reviewId)} onReturn={(note, stale) => onReturn(review, latest.round, note, stale)} title={implementer.title || agentName(review.implementerAgent)} />}
    {earlier.length > 0 && <details className="team-members-earlier review-earlier">
      <summary>{text.earlier(earlier.length)}</summary>
      {earlier.map((round) => <div className="review-round" key={round.round}>
        <p className="review-round-heading"><StateMark state={REVIEW_MARK[round.status]} /><span>{text.round(round.round)} · {text.status[round.status]}</span></p>
        <RoundDetail loadFindings={loadFindings} reviewId={review.reviewId} round={round} />
      </div>)}
    </details>}
  </li>;
}

type Findings = ReviewFindings | "loading" | { failed: string };

/** A round's evidence, brief and findings, the findings read when unfolded. */
function RoundDetail({ reviewId, round, loadFindings }: {
  reviewId: string;
  round: ReviewRound;
  loadFindings: (reviewId: string, round: number) => Promise<ReviewFindings>;
}) {
  const text = useReviewText();
  const [findings, setFindings] = useState<Findings>();
  const [open, setOpen] = useState(false);
  const finished = !roundActive(round.status);
  // Read when first unfolded, and again once the round has finished.
  useEffect(() => {
    if (!open || !finished) return;
    let current = true;
    setFindings("loading");
    loadFindings(reviewId, round.round).then(
      (read) => { if (current) setFindings(read); },
      (cause: unknown) => { if (current) setFindings({ failed: cause instanceof Error ? cause.message : String(cause) }); },
    );
    return () => { current = false; };
  }, [open, finished, reviewId, round.round, round.status, loadFindings]);
  return <>
    <EvidenceSummary compact evidence={round.evidence} />
    {round.status === "returned" && <p className="review-returned">{round.returnedStale ? text.returnedStale : text.returnedAt}</p>}
    <details className="team-member-part">
      <summary>{text.briefLabel}</summary>
      <div className="team-member-text">{round.brief}</div>
    </details>
    {finished && <details className="team-member-part" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>{text.findings}</summary>
      {findings === undefined || findings === "loading" ? <p className="team-member-text is-muted">{text.readingFindings}</p>
        : "failed" in findings ? <p className="team-member-text" role="alert">{findings.failed}</p>
          : <div className="team-member-text">{findings.findings ?? text.noFindings}</div>}
    </details>}
  </>;
}

/**
 * In the header beside the title: in a reviewer's conversation, the
 * conversation it reviews, which it opens; in the implementer's, its latest
 * review's state, which opens the Reviews view.
 */
export function ReviewLinks({ sessionId, reviews, sessions, agentName, onOpen, onShowReviews }: {
  sessionId: string;
  reviews: readonly Review[];
  sessions: readonly DurableSession[];
  agentName: (agent: AgentKind) => string;
  onOpen: (sessionId: string) => void;
  onShowReviews: () => void;
}) {
  const text = useReviewText();
  const mine = reviewsOf(reviews, sessionId);
  const reviewing = mine.reviewer[0];
  const implementer = reviewing ? sessions.find((session) => session.sessionId === reviewing.implementerSessionId) : undefined;
  const reviewed = mine.implementer[0];
  const round = reviewed ? latestRound(reviewed) : undefined;
  return <>
    {reviewing && implementer && <button className="header-member-of review-link" onClick={() => onOpen(implementer.sessionId)} title={text.openImplementer} type="button">
      <Icon name="review" size={12} /><span>{text.reviews(implementer.title || agentName(reviewing.implementerAgent))}</span>
    </button>}
    {reviewed && round && <button className={`header-member-of review-link is-${round.status}`} onClick={onShowReviews} title={text.view} type="button">
      <StateMark state={REVIEW_MARK[round.status]} /><span>{text.reviewedBy(agentName(reviewed.reviewerAgent), text.status[round.status])}</span>
    </button>}
  </>;
}

/**
 * A finished round's findings, given back to the implementer as its next
 * message when the user chooses, with a note of the user's if they write one.
 */
function ReturnFindings({ title, connected, onReturn, loadFreshness }: {
  title: string;
  connected: boolean;
  onReturn: (note: string, stale: boolean) => Promise<void>;
  loadFreshness: () => Promise<ReviewStaleness>;
}) {
  const text = useReviewText();
  const [note, setNote] = useState("");
  const [returning, setReturning] = useState(false);
  const [failed, setFailed] = useState<string>();
  const [freshness, setFreshness] = useState<ReviewStaleness>();
  const loadRef = useRef(loadFreshness);
  loadRef.current = loadFreshness;
  // Whether the work is still the revision reviewed: read when shown, and
  // again on request or when a return is refused for it.
  const check = useCallback(() => {
    loadRef.current().then(setFreshness, () => setFreshness(undefined));
  }, []);
  useEffect(check, [check]);
  const stale = freshness?.freshness === "stale";
  async function send() {
    setReturning(true);
    setFailed(undefined);
    try {
      await onReturn(note.trim(), stale);
    } catch (cause) {
      const failure = rpcFailure(cause instanceof Error ? cause.message : String(cause));
      if (failure.code === REVIEW_STALE) check();
      else setFailed(text.returnFailed(failure.message));
    } finally {
      setReturning(false);
    }
  }
  const changed = freshness?.changed.map((file) => file.path) ?? [];
  return <div className="review-return">
    {stale && <div className="review-stale" role="status">
      <p>{text.staleWork(changed.slice(0, 3).join(", "), changed.length - Math.min(changed.length, 3) + (freshness?.changedOmitted ?? 0))}</p>
      <p>{text.staleHint}</p>
    </div>}
    {freshness?.freshness === "unknown" && <p className="review-return-hint">{text.unknownWork}</p>}
    <label className="review-return-note"><span>{text.returnNote}</span>
      <textarea disabled={returning} maxLength={4000} onChange={(event) => setNote(event.target.value)} rows={2} value={note} />
    </label>
    <p className="review-return-hint">{text.returnHint}</p>
    {failed && <p className="team-member-text" role="alert">{failed}</p>}
    <span className="review-return-actions">
      <button className={`button ${stale ? "ghost" : "primary"} compact`} disabled={!connected || returning} onClick={() => void send()} type="button">{returning ? text.returning : stale ? text.returnStale(title) : text.returnTo(title)}</button>
      <button className="text-button" disabled={returning} onClick={check} type="button">{text.checkAgain}</button>
    </span>
  </div>;
}

/**
 * Under a reviewer's request in its transcript, what Synchord sent with the
 * brief; in the implementer's, the returned findings Synchord sent.
 */
export function ReviewRequestEvidence({ evidence, returned = false }: { evidence: string; returned?: boolean }) {
  const text = useReviewText();
  return <details className="review-request-evidence">
    <summary>{!returned && <><Icon name="review" size={12} /><span>{text.requestMark}</span></>}<small>{returned ? text.returnedMessage : text.requestEvidence}</small></summary>
    <pre>{evidence}</pre>
  </details>;
}

/** What begins a turn that returned a review's findings. */
export function ReviewReturnedNote({ origin }: { origin: Extract<TurnOrigin, { type: "review" }> }) {
  const text = useReviewText();
  return <>{text.returnedTurn(origin.reviewer ? AGENT_PRODUCT_NAMES[origin.reviewer] : "Agent", origin.round)}</>;
}
