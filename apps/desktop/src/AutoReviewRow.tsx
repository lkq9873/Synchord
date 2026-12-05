import { useState } from "react";

import { extensionRefusal } from "./agentdText";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { rpcFailure } from "./reviewPresentation";
import { displayCommand } from "./shellDisplay";
import { callAgentd } from "./rpc";
import { StateMark, type MarkState } from "./stateMarks";
import type { ToolDetail } from "./generated/ToolDetail";
import type { ToolActivity } from "./sessionHydration";

type AutoReview = Extract<ToolDetail, { type: "auto_review" }>;

const MARK: Record<string, MarkState> = {
  reviewing: "running",
  approved: "completed",
  denied: "failed",
  timed_out: "failed",
  aborted: "cancelled",
};

/**
 * One judgement of Codex's automatic reviewer, which decides approvals in
 * the person's place ("Approve for me"): what it judged, its verdict and
 * reasons, and, for a denial, one more attempt the person can allow, as
 * Codex's own `/approve` does. `sessionId` is the live conversation's; a
 * denial can be allowed only while its Agent runs.
 */
export function AutoReviewRow({ tool, detail, sessionId }: { tool: ToolActivity; detail: AutoReview; sessionId?: string }) {
  const text = useUiText().autoReview;
  const running = tool.status === "in_progress" || tool.status === "pending";
  // A review the turn's end cut short has no verdict of its own.
  const outcome = detail.outcome ?? (running ? "reviewing" : "aborted");
  const denied = outcome === "denied";
  const [open, setOpen] = useState(denied);
  // Codex's reviewer names a command with the shell wrapper Codex adds.
  const action = displayCommand(detail.action);
  const summary = (
    <>
      <span className="tool-activity-icon" aria-hidden="true"><Icon name="shield" size={13} /></span>
      <span className="tool-activity-verb">{text.outcome[outcome]}</span>
      <code className="tool-activity-subject">{action.split("\n", 1)[0]}</code>
      {detail.risk && <span className="tool-activity-meta auto-review-risk" data-risk={detail.risk}>{text.risk[detail.risk]}</span>}
      <span className="tool-activity-status" title={text.outcome[outcome]}><StateMark state={MARK[outcome]} /><span className="visually-hidden">{text.outcome[outcome]}</span></span>
    </>
  );
  return (
    <details className="tool-activity auto-review" data-outcome={outcome} data-status={tool.status} open={open} onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary className="tool-activity-row">{summary}</summary>
      <div className="tool-activity-body">
        <pre className="tool-command" title={detail.action}>{action}</pre>
        {detail.rationale && <p className="auto-review-rationale"><strong>{text.rationale}</strong> {detail.rationale}</p>}
        {detail.authorization && <small className="tool-activity-note">{text.authorization(text.authorizationLevel[detail.authorization])}</small>}
        {denied && (detail.allowed
          ? <p className="auto-review-allowed" role="status">{text.allowed}</p>
          : sessionId && <AllowOnce sessionId={sessionId} toolCallId={tool.id} />)}
      </div>
    </details>
  );
}

function AllowOnce({ sessionId, toolCallId }: { sessionId: string; toolCallId: string }) {
  const text = useUiText().autoReview;
  const locale = useLocale();
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<string>();
  async function allow() {
    if (pending) return;
    setPending(true);
    setFailure(undefined);
    try {
      await callAgentd("session.allowDeniedAction", { sessionId, toolCallId });
    } catch (cause) {
      const { message } = rpcFailure(cause instanceof Error ? cause.message : String(cause));
      setFailure(extensionRefusal(locale, message) ?? message);
    } finally {
      setPending(false);
    }
  }
  return (
    <div className="auto-review-actions">
      <button className="button compact" disabled={pending} onClick={() => void allow()} type="button">{pending ? text.allowing : text.allow}</button>
      <small className="tool-activity-note">{text.allowHint}</small>
      {failure && <span role="alert">{failure}</span>}
    </div>
  );
}
