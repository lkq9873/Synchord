import { useEffect, useRef, useState } from "react";

import { Icon } from "./Icon";
import { modelSelectLabel } from "./agentTransports";
import type { AgentKind } from "./generated/AgentKind";
import type { DurableSession } from "./generated/DurableSession";
import type { PrepareReviewResponse } from "./generated/PrepareReviewResponse";
import type { ReviewEvidence } from "./generated/ReviewEvidence";
import type { ReviewerChoice } from "./generated/ReviewerChoice";
import { useModalBehavior } from "./modalBehavior";
import { PREPARED_EVIDENCE_STALE, evidenceCounts, formatBytes, rpcFailure, shortId } from "./reviewPresentation";
import { useReviewText, type ReviewText } from "./reviewText";
import type { AgentChoice, RenderAvatar } from "./SessionTeamPanel";

/** The conversation whose work is to be reviewed. */
export interface ReviewImplementer {
  sessionId: string;
  title: string;
  agent: AgentKind;
  agentName: string;
  workspacePath: string;
}

type Evidence = PrepareReviewResponse | "loading" | { failed: string };

/** Files listed before the rest are counted. */
const FILES_SHOWN = 8;

/**
 * Ask another Agent's conversation to review a conversation's work (stage 5):
 * a new conversation on an Agent, or one that exists; the user's brief; and
 * the evidence Synchord will send with it, read from the workspace and the
 * conversation's record before anything is sent. It replaced the handoff
 * draft, which only filled another conversation's composer and recorded no
 * relationship.
 */
export function ReviewRequestDialog({ implementer, agents, sessions, sessionLabel, initialReviewerId, nextRound, busy, renderAvatar, onClose, onPrepare, onRequest }: {
  implementer: ReviewImplementer;
  /** Another round of a review: its reviewer is fixed. */
  nextRound?: { round: number; reviewerTitle: string; reviewerAgent: AgentKind };
  /** Agents a new reviewer may start on, with their models and efforts. */
  agents: readonly AgentChoice[];
  sessions: readonly DurableSession[];
  sessionLabel: (session: DurableSession) => string;
  /** An existing conversation chosen before the dialog opened. */
  initialReviewerId?: string;
  /** The implementer's turn is running. */
  busy: boolean;
  renderAvatar?: RenderAvatar;
  onClose: () => void;
  onPrepare: () => Promise<PrepareReviewResponse>;
  /** Resolves once the review is recorded and its request sent; no
   *  reviewer is chosen for another round. */
  onRequest: (reviewer: ReviewerChoice | undefined, brief: string, expectedWorkspaceTree: string | undefined) => Promise<void>;
}) {
  const text = useReviewText();
  const others = sessions.filter((session) => session.sessionId !== implementer.sessionId);
  const [mode, setMode] = useState<"new" | "existing">(initialReviewerId ? "existing" : "new");
  // Another Agent than the implementer's, when there is one.
  const [agent, setAgent] = useState<AgentKind | "">(() => (agents.find((choice) => choice.id !== implementer.agent) ?? agents[0])?.id ?? "");
  const [model, setModel] = useState("");
  const [effort, setEffort] = useState("");
  const [existingId, setExistingId] = useState(initialReviewerId ?? "");
  const [brief, setBrief] = useState(nextRound ? text.nextBrief : text.defaultBrief);
  const [evidence, setEvidence] = useState<Evidence>("loading");
  const [notice, setNotice] = useState<string>();
  const [failure, setFailure] = useState<string>();
  const [sending, setSending] = useState(false);
  const sendingRef = useRef(false);
  const ref = useModalBehavior(true, () => { if (!sendingRef.current) onClose(); });
  const onPrepareRef = useRef(onPrepare);
  onPrepareRef.current = onPrepare;

  function read() {
    setEvidence("loading");
    onPrepareRef.current().then(setEvidence, (cause: unknown) => setEvidence({ failed: rpcFailure(cause instanceof Error ? cause.message : String(cause)).message }));
  }
  useEffect(read, []);

  const choice = agents.find((candidate) => candidate.id === agent);
  const efforts = choice?.efforts?.(model) ?? [];
  const existing = others.find((session) => session.sessionId === existingId);
  const trimmed = brief.trim();
  const reviewer: ReviewerChoice | undefined = mode === "new"
    ? (agent ? { type: "new", agent, ...(model ? { model } : {}), ...(effort ? { reasoningEffort: effort } : {}) } : undefined)
    : (existing ? { type: "existing", sessionId: existing.sessionId } : undefined);
  const ready = typeof evidence === "object" && !("failed" in evidence);
  const canSend = (Boolean(reviewer) || Boolean(nextRound)) && ready && trimmed.length > 0 && !trimmed.startsWith("/") && !busy && !sending;

  async function send() {
    if (!canSend || sendingRef.current || !ready) return;
    sendingRef.current = true;
    setSending(true);
    setFailure(undefined);
    setNotice(undefined);
    try {
      await onRequest(nextRound ? undefined : reviewer, trimmed, evidence.evidence.revision.workspaceTree);
      onClose();
    } catch (cause) {
      const failed = rpcFailure(cause instanceof Error ? cause.message : String(cause));
      if (failed.code === PREPARED_EVIDENCE_STALE) {
        setNotice(text.stale);
        read();
      } else {
        setFailure(text.failed(failed.message));
      }
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  }

  return <div className="dialog-backdrop" role="presentation">
    <div aria-labelledby="review-request-title" aria-modal="true" className="handoff-dialog review-request-dialog" ref={ref} role="dialog" tabIndex={-1}>
      <header className="daily-dialog-heading">
        <div><span className="kicker">{text.kicker}</span><h2 id="review-request-title">{nextRound ? text.nextTitle(nextRound.round) : text.title}</h2><p>{nextRound ? text.nextIntro : text.intro}</p></div>
        <button aria-label={text.cancel} className="icon-button" disabled={sending} onClick={onClose} type="button"><Icon name="close" size={16} /></button>
      </header>
      <div className="daily-dialog-body">
        <div className="handoff-source"><span>{text.work}</span><strong>{implementer.title}</strong><small>{implementer.agentName} · {implementer.workspacePath}</small></div>
        {nextRound ? <div className="handoff-source review-fixed-reviewer"><span>{text.reviewer}</span><strong className="review-agent-select">{renderAvatar?.(nextRound.reviewerAgent, 18)}{nextRound.reviewerTitle}</strong></div>
        : <fieldset className="review-reviewer" disabled={sending}>
          <legend>{text.reviewer}</legend>
          <div className="review-mode" role="radiogroup" aria-label={text.reviewer}>
            <label className={mode === "new" ? "is-selected" : ""}><input checked={mode === "new"} name="review-mode" onChange={() => setMode("new")} type="radio" />{text.newConversation}</label>
            <label className={mode === "existing" ? "is-selected" : ""}><input checked={mode === "existing"} name="review-mode" onChange={() => setMode("existing")} type="radio" />{text.existingConversation}</label>
          </div>
          {mode === "new" ? <div className="review-new-reviewer">
            <label className="compact-field"><span>{text.agent}</span>
              <span className="review-agent-select">{agent && renderAvatar?.(agent, 18)}
                <select onChange={(event) => { setAgent(event.target.value as AgentKind); setModel(""); setEffort(""); }} value={agent}>
                  {agents.map((candidate) => <option key={candidate.id} value={candidate.id}>{candidate.name}</option>)}
                </select>
              </span>
            </label>
            {Boolean(choice?.models?.length) && <label className="compact-field"><span>{text.model}</span>
              <select onChange={(event) => { setModel(event.target.value); setEffort(""); }} value={model}>
                <option value="">{text.defaultChoice}</option>
                {choice?.models?.map((candidate) => <option key={candidate.id} title={candidate.description} value={candidate.id}>{modelSelectLabel(candidate)}</option>)}
              </select>
              {choice?.models?.find((candidate) => candidate.id === model)?.description && <small>{choice.models.find((candidate) => candidate.id === model)?.description}</small>}
            </label>}
            {efforts.length > 0 && <label className="compact-field"><span>{text.effort}</span>
              <select onChange={(event) => setEffort(event.target.value)} value={effort}>
                <option value="">{text.defaultChoice}</option>
                {efforts.map((candidate) => <option key={candidate} value={candidate}>{candidate}</option>)}
              </select>
            </label>}
          </div> : <div className="review-existing-reviewer">
            <label className="compact-field"><span>{text.existingConversation}</span>
              <select onChange={(event) => setExistingId(event.target.value)} value={existingId}>
                <option value="">{text.chooseConversation}</option>
                {others.map((session) => <option key={session.sessionId} value={session.sessionId}>{sessionLabel(session)}</option>)}
              </select>
            </label>
            {others.length === 0 && <p className="daily-help">{text.noConversations}</p>}
            {existing && existing.workspacePath !== implementer.workspacePath && <p className="daily-help" role="note">{text.otherWorkspace}</p>}
          </div>}
        </fieldset>}
        <label className="compact-field"><span>{text.brief}</span>
          <textarea disabled={sending} maxLength={16000} onChange={(event) => setBrief(event.target.value)} rows={4} value={brief} />
        </label>
        {trimmed.startsWith("/") && <p className="daily-help" role="note">{text.briefSlash}</p>}
        <section aria-label={text.evidence} className="review-evidence">
          <div className="review-evidence-heading">
            <strong>{text.evidence}</strong>
            <button className="text-button" disabled={sending || evidence === "loading"} onClick={read} type="button">{text.refresh}</button>
          </div>
          {notice && <p className="review-evidence-notice" role="status">{notice}</p>}
          {evidence === "loading" ? <p className="daily-help">{text.reading}</p>
            : "failed" in evidence ? <p className="error" role="alert">{text.evidenceFailed(evidence.failed)}</p>
              : <><EvidenceSummary evidence={evidence.evidence} />
                <details className="review-evidence-text"><summary>{text.showText}</summary><pre>{evidence.evidenceText}</pre></details></>}
        </section>
        {busy && <p className="daily-help" role="note">{text.busy}</p>}
        {failure && <p className="error" role="alert">{failure}</p>}
      </div>
      <footer className="daily-dialog-footer">
        <button className="button ghost" disabled={sending} onClick={onClose} type="button">{text.cancel}</button>
        <button className="button primary" disabled={!canSend} onClick={() => void send()} type="button">{sending ? text.sending : text.send}</button>
      </footer>
    </div>
  </div>;
}

/** The revision, the diff's files and the checks a round carries. */
export function EvidenceSummary({ evidence, compact = false }: { evidence: ReviewEvidence; compact?: boolean }) {
  const text = useReviewText();
  const counts = evidenceCounts(evidence);
  const shown = compact ? [] : evidence.files.slice(0, FILES_SHOWN);
  const more = counts.files - shown.length;
  return <ul className={`review-evidence-summary${compact ? " is-compact" : ""}`}>
    <li><span>{revisionLine(evidence, text)}</span></li>
    {evidence.revision.repository && evidence.revision.tree && <li>
      <span>{evidence.sinceRound ? text.changedSince(evidence.sinceRound, counts.files, counts.added, counts.removed) : text.files(counts.files, counts.added, counts.removed)}</span>
      {shown.length > 0 && <ul className="review-evidence-files">
        {shown.map((file) => <li key={file.path}>
          <code>{file.status}</code><span title={file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}>{file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}</span>
          <small>{file.added === undefined ? text.binary : `+${file.added} −${file.removed ?? 0}`}</small>
        </li>)}
        {more > 0 && <li className="is-more">{text.moreFiles(more)}</li>}
      </ul>}
    </li>}
    <li><span>{text.checks(counts.passed, counts.failed, counts.other)}</span>
      {!compact && evidence.checks.length > 0 && <ul className="review-evidence-checks">
        {evidence.checks.map((check) => <li className={`is-${check.outcome}`} key={check.command}>
          <small>{text.outcome[check.outcome]}{check.exitCode !== undefined && check.outcome !== "passed" ? ` (${check.exitCode})` : ""}</small><code>{check.command}</code>
        </li>)}
      </ul>}
    </li>
    <li><span>{text.turns(evidence.turns)}</span></li>
    {evidence.diffOmittedBytes > 0 && <li className="is-note"><span>{text.diffOmitted(formatBytes(evidence.diffOmittedBytes))}</span></li>}
  </ul>;
}

function revisionLine(evidence: ReviewEvidence, text: ReviewText): string {
  const revision = evidence.revision;
  if (!revision.repository) return text.notRepository;
  if (!revision.tree) return text.noRevision(evidence.problem ?? "");
  const place = revision.branch ?? text.detached;
  return revision.head ? text.revision(place, shortId(revision.head)) : text.noCommit(place);
}
