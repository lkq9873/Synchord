import { useState } from "react";

import type { GrokFeedbackParams } from "./generated/GrokFeedbackParams";
import type { GrokFeedbackPreview } from "./generated/GrokFeedbackPreview";
import type { GrokFeedbackResult } from "./generated/GrokFeedbackResult";
import type { SubmitGrokFeedbackParams } from "./generated/SubmitGrokFeedbackParams";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";
import { serviceMessage } from "./serviceText";

/**
 * Grok Build's `/feedback`, in two steps (`session.grokFeedback.preview`,
 * then `.submit`), as Muse Code's is. Grok Build sends a report the moment
 * it is given one -- its own `/feedback <text>` has no confirmation -- so
 * the words are written here, everything Synchord will send is shown whole
 * with what Grok Build adds to it (the service's explanation, measured on
 * 1.0.89), and only "Send" sends, the previewed text exactly.
 */
export function GrokFeedbackDialog({ sessionId, initialText = "", onClose }: { sessionId: string; initialText?: string; onClose: () => void }) {
  const text = useUiText().grokFeedback;
  const locale = useLocale();
  const [words, setWords] = useState(initialText);
  const [preview, setPreview] = useState<GrokFeedbackPreview>();
  const [receipt, setReceipt] = useState<GrokFeedbackResult>();
  const [failure, setFailure] = useState<string>();
  const [busy, setBusy] = useState(false);
  const dialogRef = useModalBehavior(true, () => { if (!busy) onClose(); });
  const said = (cause: unknown) => serviceMessage(locale, cause instanceof Error ? cause.message : String(cause));
  const ready = words.trim().length > 0 && !busy;

  async function look() {
    if (!ready) return;
    const filled: GrokFeedbackParams = { sessionId, text: words };
    setBusy(true);
    setFailure(undefined);
    try {
      setPreview(await callAgentd<GrokFeedbackPreview>("session.grokFeedback.preview", filled));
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
      // What was shown is what goes: the preview's own text, confirmed.
      const confirmed: SubmitGrokFeedbackParams = { sessionId: preview.sessionId, text: preview.text, confirmed: true };
      setReceipt(await callAgentd<GrokFeedbackResult>("session.grokFeedback.submit", confirmed));
    } catch (cause) {
      setFailure(said(cause));
    } finally {
      setBusy(false);
    }
  }

  const outcome = receipt && (receipt.outcome === "submitted" ? text.sent : receipt.outcome === "local_only" ? text.keptHere : text.answered(receipt.outcome));

  return (
    <div className="dialog-backdrop" role="presentation" onClick={() => { if (!busy) onClose(); }}>
      <div aria-labelledby="grok-feedback-title" aria-modal="true" className="rewind-dialog memories-dialog muse-feedback" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="grok-feedback-title">{text.title}</h2>
        {receipt ? <div role="status"><p><strong>{outcome}</strong></p></div> : preview ? <>
          <p className="rewind-note">{text.previewIntro}</p>
          <dl className="muse-feedback-sent">
            <dt>{text.words}</dt><dd><pre className="config-import-text">{preview.text}</pre></dd>
          </dl>
          <p className="muse-feedback-heading">{text.request}</p>
          <pre className="config-import-text">{preview.payload}</pre>
          <p className="rewind-note">{serviceMessage(locale, preview.explanation)}</p>
        </> : <>
          <p className="rewind-note">{text.intro}</p>
          <label className="muse-feedback-field">
            <span>{text.words}</span>
            <textarea disabled={busy} onChange={(event) => setWords(event.target.value)} rows={5} value={words} />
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
