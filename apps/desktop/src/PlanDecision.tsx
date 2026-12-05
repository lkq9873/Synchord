import type { SessionPlanDecision } from "./generated/SessionPlanDecision";
import { useUiText } from "./locale";

/**
 * A plan Codex finished in plan mode, waiting to be carried out: Codex's own three ways on, as its
 * terminal asks "Implement this plan?" -- carry it out here, carry it out in a
 * fresh conversation with clean context (this one kept), or stay in plan mode.
 * Shown only from the conversation's `pendingPlan`, one press at a time; the
 * service changes the mode itself, never Synchord before it.
 */
export function PlanDecision({ deciding, failure, freshUnavailable, onDecide, onOpenPrepared }: {
  /** The press under way: every choice waits for it. */
  deciding?: SessionPlanDecision;
  failure?: string;
  /** A conversation outside a project carries a plan out in place only. */
  freshUnavailable: boolean;
  onDecide: (decision: SessionPlanDecision) => void;
  /** A fresh conversation the failed start left, to look at. */
  onOpenPrepared?: () => void;
}) {
  const text = useUiText().planDecision;
  const busy = deciding !== undefined;
  return <section aria-label={text.title} className="plan-decision">
    <strong>{text.title}</strong>
    <div className="plan-decision-actions">
      <button className="button primary" disabled={busy} onClick={() => onDecide("implement")} type="button">{deciding === "implement" ? text.starting : text.implement}</button>
      <button className="button secondary" disabled={busy || freshUnavailable} onClick={() => onDecide("implement_fresh")} title={freshUnavailable ? text.freshUnavailable : text.freshHint} type="button">
        {deciding === "implement_fresh" ? text.starting : text.implementFresh}
      </button>
      <button className="button ghost" disabled={busy} onClick={() => onDecide("keep_planning")} type="button">{text.keepPlanning}</button>
    </div>
    {freshUnavailable && <small className="plan-decision-note">{text.freshUnavailable}</small>}
    {failure && <p className="plan-decision-failure" role="alert">{text.failed(failure)}{onOpenPrepared && <> <button className="text-button" onClick={onOpenPrepared} type="button">{text.openPrepared}</button></>}</p>}
  </section>;
}
