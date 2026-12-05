import { useContext, useRef, useState, type ReactNode } from "react";

import { chunkRanges, selectionSource } from "./answerSelection";
import { FeedbackContext, type Feedback } from "./feedback";
import type { FeedbackDraft } from "./generated/FeedbackDraft";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import type { AnswerChunk } from "./sessionHydration";

/**
 * A passage of an ended answer, open to feedback: choosing words in it
 * brings a quiet Comment button beside them; the comment is written under the
 * passage, quoting it, and kept as a draft with the conversation's others
 * until they are sent together. Without the conversation's feedback (an old
 * service, a closed conversation) it is the answer and nothing more.
 */
export function AnswerPassage({ turnId, chunks, source, children }: { turnId: string; chunks: readonly AnswerChunk[]; source: string; children: ReactNode }) {
  const feedback = useContext(FeedbackContext);
  const text = useUiText().feedback;
  const root = useRef<HTMLDivElement>(null);
  const [chosen, setChosen] = useState<{ start: number; end: number; x: number; y: number }>();
  const [writing, setWriting] = useState(false);
  const [comment, setComment] = useState("");
  const [busy, setBusy] = useState(false);
  if (!feedback) return <>{children}</>;

  const pick = () => {
    if (writing) return;
    const selection = globalThis.getSelection?.();
    const element = root.current;
    const place = selection && element ? selectionSource(selection, element, source) : undefined;
    if (!place || !selection || !element) { setChosen(undefined); return; }
    // Beside the chosen words where the page measures them (a headless one does not).
    const range = selection.getRangeAt(0);
    const rect = typeof range.getBoundingClientRect === "function" ? range.getBoundingClientRect() : undefined, box = element.getBoundingClientRect();
    setChosen({ ...place, x: rect ? Math.max(0, Math.min(rect.right - box.left, box.width - 80)) : 0, y: rect ? rect.bottom - box.top + 4 : 0 });
  };
  const close = () => { setChosen(undefined); setWriting(false); setComment(""); };
  async function add() {
    if (!chosen || !comment.trim()) return;
    setBusy(true);
    try {
      await feedback!.add({ type: "answer", turn_id: turnId, ranges: chunkRanges(chunks, chosen.start, chosen.end) }, source.slice(chosen.start, chosen.end), comment.trim());
      globalThis.getSelection?.()?.removeAllRanges();
      close();
    } catch { /* the tray says why; the comment stays to try again */ } finally { setBusy(false); }
  }

  return <div className="answer-passage" onKeyUp={pick} onMouseUp={pick} ref={root}>
    {children}
    {chosen && !writing && <button className="answer-annotate" onClick={() => setWriting(true)} onMouseDown={(event) => event.preventDefault()} style={{ left: chosen.x, top: chosen.y }} type="button">
      <Icon name="annotate" size={13} /><span>{text.annotate}</span>
    </button>}
    {chosen && writing && <div className="answer-comment" role="group" aria-label={text.annotate}>
      <blockquote>{source.slice(chosen.start, chosen.end)}</blockquote>
      <textarea aria-label={text.comment} autoFocus onChange={(event) => setComment(event.target.value)} onKeyDown={(event) => { if (event.key === "Escape") close(); if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) void add(); }}
        placeholder={text.commentPlaceholder} rows={2} value={comment} />
      <div className="answer-comment-actions">
        <button className="button ghost compact" onClick={close} type="button">{text.cancel}</button>
        <button className="button primary compact" disabled={busy || !comment.trim()} onClick={() => void add()} type="button">{text.add}</button>
      </div>
    </div>}
  </div>;
}

/**
 * The conversation's feedback drafts above its composer: how many there
 * are, each one's place and words when opened -- its comment editable, the
 * draft removable -- an optional note, and one Send that makes them a single
 * turn. A send the service could not prove reached the Agent is said, and
 * never sent again by itself.
 */
export function FeedbackTray({ feedback }: { feedback: Feedback }) {
  const text = useUiText().feedback;
  const [open, setOpen] = useState(false);
  const [note, setNote] = useState("");
  const [sending, setSending] = useState(false);
  const count = feedback.drafts.length;
  if (count === 0 && feedback.lastSend?.status !== "uncertain" && !feedback.failure) return null;
  async function send() {
    setSending(true);
    try { await feedback.send(note.trim()); setNote(""); setOpen(false); } catch { /* said below */ } finally { setSending(false); }
  }
  return <section aria-label={text.title} className="feedback-tray">
    <div className="feedback-tray-head">
      {count > 0 && <button aria-expanded={open} className="feedback-tray-toggle" onClick={() => setOpen(!open)} type="button">
        <Icon name="annotate" size={14} /><span>{text.count(count)}</span><Icon name="chevron" size={12} />
      </button>}
      {count > 0 && <button className="button primary compact" disabled={sending} onClick={() => void send()} type="button">{sending ? text.sending : text.send(count)}</button>}
    </div>
    {feedback.lastSend?.status === "uncertain" && <p className="feedback-note is-warning" role="status">{text.uncertain}</p>}
    {feedback.stale && <p className="feedback-note" role="status">{text.stale}</p>}
    {feedback.failure && <p className="feedback-note is-error" role="alert">{feedback.failure}</p>}
    {open && count > 0 && <>
      <ul className="feedback-drafts">{feedback.drafts.map((draft) => <DraftRow draft={draft} feedback={feedback} key={draft.id} />)}</ul>
      <input aria-label={text.note} className="feedback-note-input" onChange={(event) => setNote(event.target.value)} placeholder={text.note} value={note} />
    </>}
  </section>;
}

function DraftRow({ draft, feedback }: { draft: FeedbackDraft; feedback: Feedback }) {
  const text = useUiText().feedback;
  const [editing, setEditing] = useState(false);
  const [comment, setComment] = useState(draft.comment);
  const target = draft.target;
  const place = target.type === "answer" ? text.answer
    : `${target.path}:${target.start_line}${target.end_line > target.start_line ? `-${target.end_line}` : ""}`;
  return <li className="feedback-draft">
    <div className="feedback-draft-top">
      <span className="feedback-draft-place" title={target.type === "diff" ? `${target.repository} · ${target.layer} · ${target.side}` : undefined}>{place}</span>
      <button aria-label={text.remove} className="icon-button small" onClick={() => void feedback.remove(draft.id).catch(() => undefined)} title={text.remove} type="button"><Icon name="close" size={12} /></button>
    </div>
    <blockquote className="feedback-draft-quote">{draft.selectedText}</blockquote>
    {editing
      ? <div className="feedback-draft-edit">
        <textarea aria-label={text.comment} onChange={(event) => setComment(event.target.value)} rows={2} value={comment} />
        <div><button className="button ghost compact" onClick={() => { setEditing(false); setComment(draft.comment); }} type="button">{text.cancel}</button>
          <button className="button primary compact" disabled={!comment.trim()} onClick={() => void feedback.edit(draft.id, comment.trim()).then(() => setEditing(false), () => undefined)} type="button">{text.save}</button></div>
      </div>
      : <button className="feedback-draft-comment" onClick={() => setEditing(true)} title={text.editComment} type="button">{draft.comment}</button>}
  </li>;
}
