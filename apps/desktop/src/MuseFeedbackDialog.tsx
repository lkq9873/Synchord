import { useState } from "react";

import type { MuseFeedbackClassification } from "./generated/MuseFeedbackClassification";
import type { MuseFeedbackParams } from "./generated/MuseFeedbackParams";
import type { MuseFeedbackPreview } from "./generated/MuseFeedbackPreview";
import type { MuseFeedbackResult } from "./generated/MuseFeedbackResult";
import type { SubmitMuseFeedbackParams } from "./generated/SubmitMuseFeedbackParams";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";
import { serviceMessage } from "./serviceText";

const KINDS: readonly MuseFeedbackClassification[] = ["bug", "bad_result", "good_result", "other"];
/** Muse Code's own rule (1.4.24): the record rides only with these, and only with the environment. */
const RECORD_KINDS: ReadonlySet<MuseFeedbackClassification> = new Set(["bug", "bad_result"]);
/** The receipts that mean it went (review round 14, measured offline): every other one did not. */
const SENT: ReadonlySet<string> = new Set(["uploaded", "recorded"]);

/**
 * Muse Code's `/feedback`, in two steps (`session.museFeedback.preview`,
 * then `.submit`): the person picks what it is about, says it in their own
 * words and chooses what may go with it; the preview shows everything
 * Synchord will send, whole; only "Send" sends, with exactly the fields
 * that were previewed, so a change after the preview is previewed again.
 *
 * What Muse Code adds is said in the interface's words, as measured on
 * 1.4.24 (review round 14): `withFiles` brings the environment (versions,
 * system, model, settings) and the recent activity, not files of the
 * workspace, and the record is the whole conversation with its paths
 * blanked, a copy of which stays in Muse's data folder.
 */
export function MuseFeedbackDialog({ sessionId, initialNote = "", onClose }: { sessionId: string; initialNote?: string; onClose: () => void }) {
  const text = useUiText().museFeedback;
  const locale = useLocale();
  const [kind, setKind] = useState<MuseFeedbackClassification>();
  const [note, setNote] = useState(initialNote);
  const [environment, setEnvironment] = useState(false);
  const [record, setRecord] = useState(false);
  const [preview, setPreview] = useState<MuseFeedbackPreview>();
  const [receipt, setReceipt] = useState<MuseFeedbackResult>();
  const [failure, setFailure] = useState<string>();
  const [busy, setBusy] = useState(false);
  const dialogRef = useModalBehavior(true, () => { if (!busy) onClose(); });
  const said = (cause: unknown) => serviceMessage(locale, cause instanceof Error ? cause.message : String(cause));

  const recordAllowed = environment && kind !== undefined && RECORD_KINDS.has(kind);
  const needsNote = kind === "bug" && !note.trim();
  const ready = kind !== undefined && !needsNote && !busy;

  async function look() {
    if (!ready || !kind) return;
    const filled: MuseFeedbackParams = { sessionId, classification: kind, note, withFiles: environment, attachSessionRecord: recordAllowed && record };
    setBusy(true);
    setFailure(undefined);
    try {
      setPreview(await callAgentd<MuseFeedbackPreview>("session.museFeedback.preview", filled));
    } catch (cause) {
      setFailure(said(cause));
    } finally {
      setBusy(false);
    }
  }

  async function send() {
    if (!preview || busy) return;
    setBusy(true);
    setFailure(undefined);
    try {
      // What was shown is what goes: the preview's own fields, confirmed.
      const confirmed: SubmitMuseFeedbackParams = { sessionId: preview.sessionId, classification: preview.classification, note: preview.note,
        withFiles: preview.withFiles, attachSessionRecord: preview.attachSessionRecord, confirmed: true };
      setReceipt(await callAgentd<MuseFeedbackResult>("session.museFeedback.submit", confirmed));
    } catch (cause) {
      setFailure(said(cause));
    } finally {
      setBusy(false);
    }
  }

  const outcome = receipt && (SENT.has(receipt.outcome) ? text.sent[receipt.outcome as "uploaded" | "recorded"]
    : receipt.outcome in text.notSent ? text.notSent[receipt.outcome as keyof typeof text.notSent] : text.answered(receipt.outcome));

  return (
    <div className="dialog-backdrop" role="presentation" onClick={() => { if (!busy) onClose(); }}>
      <div aria-labelledby="muse-feedback-title" aria-modal="true" className="rewind-dialog memories-dialog muse-feedback" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="muse-feedback-title">{text.title}</h2>
        {receipt ? <div role="status">
          <p><strong>{outcome}</strong></p>
          {receipt.message && <p>{receipt.message}</p>}
          {receipt.uploadId && <p className="rewind-note">{text.uploadId(receipt.uploadId)}</p>}
          {receipt.bundlePath && <p className="rewind-note">{text.bundle} <code>{receipt.bundlePath}</code></p>}
          <p className="rewind-note">{receipt.sessionRecordAttached ? (receipt.sessionRecordTruncated ? text.recordShortened : text.recordPacked) : text.recordNot}</p>
          {receipt.sessionRecordAttached && <p className="rewind-note">{text.recordCopy}</p>}
        </div> : preview ? <>
          <p className="rewind-note">{text.previewIntro}</p>
          <dl className="muse-feedback-sent">
            <dt>{text.kind}</dt><dd>{text.kinds[preview.classification]}</dd>
            <dt>{text.environment}</dt><dd>{preview.withFiles ? text.included : text.notIncluded}</dd>
            <dt>{text.record}</dt><dd>{preview.attachSessionRecord ? text.included : text.notIncluded}</dd>
            <dt>{text.note}</dt><dd>{preview.note.trim() ? <pre className="config-import-text">{preview.note}</pre> : text.noNote}</dd>
          </dl>
          <p className="muse-feedback-heading">{text.request}</p>
          <pre className="config-import-text">{preview.payload}</pre>
          <p className="rewind-note">{text.afterSend}</p>
        </> : <>
          <p className="rewind-note">{text.intro}</p>
          <div aria-label={text.kind} className="config-import-sources" role="radiogroup">
            {KINDS.map((each) => <label key={each}>
              <input checked={kind === each} disabled={busy} name="muse-feedback-kind" onChange={() => setKind(each)} type="radio" />
              <span>{text.kinds[each]}</span>
            </label>)}
          </div>
          <label className="muse-feedback-field">
            <span>{text.note}</span>
            <textarea disabled={busy} onChange={(event) => setNote(event.target.value)} rows={5} value={note} />
          </label>
          {needsNote && <p className="rewind-note" role="note">{text.noteNeeded}</p>}
          <label className="muse-feedback-check">
            <input checked={environment} disabled={busy} onChange={(event) => setEnvironment(event.target.checked)} type="checkbox" />
            <span><strong>{text.environment}</strong><small>{text.environmentAbout}</small></span>
          </label>
          <label className="muse-feedback-check">
            <input checked={recordAllowed && record} disabled={busy || !recordAllowed} onChange={(event) => setRecord(event.target.checked)} type="checkbox" />
            <span><strong>{text.record}</strong><small>{recordAllowed ? text.recordAbout : text.recordNeeds}</small></span>
          </label>
        </>}
        {failure && <p role="alert">{text.failed(failure)}</p>}
        <div className="rewind-actions">
          {receipt ? <button className="button primary" onClick={onClose} type="button">{text.close}</button> : preview ? <>
            <button className="button ghost" disabled={busy} onClick={() => { setPreview(undefined); setFailure(undefined); }} type="button">{text.back}</button>
            <button className="button primary" disabled={busy} onClick={() => void send()} type="button">{busy ? text.sending : text.send}</button>
          </> : <>
            <button className="button ghost" disabled={busy} onClick={onClose} type="button">{text.cancel}</button>
            <button className="button primary" disabled={!ready} onClick={() => void look()} type="button">{busy ? text.looking : text.preview}</button>
          </>}
        </div>
      </div>
    </div>
  );
}
