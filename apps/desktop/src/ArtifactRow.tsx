import { useContext, useRef, useState } from "react";

import { selectionSource } from "./answerSelection";
import { ArtifactReviewContext, sourceLines } from "./ArtifactReview";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { RichMessage } from "./RichMessage";
import { StateMark, type MarkState } from "./stateMarks";
import type { ToolCallStatus } from "./generated/ToolCallStatus";
import type { ToolDetail } from "./generated/ToolDetail";
import type { ToolActivity } from "./sessionHydration";
import type { WorkspaceReference } from "./workspaceReferences";

type Artifact = Extract<ToolDetail, { type: "artifact" }>;

const MARK: Record<ToolCallStatus, MarkState> = {
  pending: "waiting",
  in_progress: "running",
  completed: "completed",
  cancelled: "cancelled",
  failed: "failed",
};

/** A document written to be read: Markdown, as the plan and the walkthrough are. */
const READABLE = /\.(md|markdown|mdx)$/i;
/**
 * The conversation's own working files in its artifact folder (`scratch/`, the
 * server's `.system_generated/`): the Agent's, not the person's. The service
 * shows them as file edits now; a record from before still has them here.
 */
const WORKING = /[\\/]brain[\\/][^\\/]+[\\/](?:scratch|\.system_generated)[\\/]/;

/** A file's text as a code block, fenced longer than any run of backticks in it. */
function asCode(name: string, text: string): string {
  const fence = "`".repeat(Math.max(3, ...Array.from(text.matchAll(/`+/g), (run) => run[0].length + 1)));
  const language = /\.([a-z0-9]+)$/i.exec(name)?.[1]?.toLowerCase() ?? "";
  return `${fence}${language}\n${text}\n${fence}`;
}

/** Words selected in the document, and where to ask about them. */
interface Chosen { quote: string; top: number; left: number; startLine?: number; endLine?: number }

/**
 * A document the Agent wrote for the person rather than for the workspace --
 * Antigravity's implementation plan, its walkthrough -- shown as the document,
 * open, the way its own app opens it beside the conversation. One it asks to
 * have reviewed says so: the Agent has stopped there, and the reply to it is
 * the review. Where its conversation takes reviews (Antigravity's), words selected in it are commented on in place;
 * the comments gather above the composer and go with the next message, and
 * Proceed is its own app's approval.
 */
export function ArtifactRow({ tool, detail, onOpenReference, onReply, workspacePath }: {
  tool: ToolActivity;
  detail: Artifact;
  onOpenReference: (reference: WorkspaceReference) => void;
  /** Present on the latest turn once it has ended: the plan's approval is a reply. */
  onReply?: (text: string) => void;
  workspacePath: string;
}) {
  const text = useUiText().timeline;
  const words = useUiText().artifactReview;
  const review = useContext(ArtifactReviewContext);
  const running = tool.status === "in_progress" || tool.status === "pending";
  const failed = tool.status === "failed" || tool.status === "cancelled";
  // A Markdown document for the person opens as a page; anything else -- a
  // script, a log, a working file -- is its text as code, closed until asked
  // for (five probe scripts drawn as open pages of prose).
  const readable = READABLE.test(detail.name) && !WORKING.test(detail.path ?? "");
  const label = failed ? text.documentFailed : running ? text.writingDocument : detail.review ? text.documentForReview : readable ? text.document : text.artifactFile;
  const source = detail.content?.text;
  // Commented on while the turn that wrote it is the latest and has ended.
  const commenting = Boolean(readable && review && onReply && detail.review && tool.status === "completed" && source);
  const bodyRef = useRef<HTMLDivElement>(null);
  const documentRef = useRef<HTMLDivElement>(null);
  const [chosen, setChosen] = useState<Chosen>();
  const [writing, setWriting] = useState<Chosen & { comment: string }>();
  const own = review?.pending.filter((each) => each.artifactName === detail.name).length ?? 0;
  function choose() {
    if (!commenting || writing) return;
    const selection = window.getSelection();
    const quote = selection?.toString().trim();
    const page = documentRef.current, body = bodyRef.current;
    if (!selection || !quote || selection.rangeCount === 0 || !page || !body) { setChosen(undefined); return; }
    const range = selection.getRangeAt(0);
    if (!page.contains(range.startContainer) || !page.contains(range.endContainer)) { setChosen(undefined); return; }
    const where = source ? selectionSource(selection, page, source) : undefined;
    // Where the words are drawn, where the page can say (a test's page cannot).
    const box = typeof range.getBoundingClientRect === "function" ? range.getBoundingClientRect() : undefined, base = body.getBoundingClientRect();
    setChosen({ quote, top: box ? Math.max(0, box.bottom - base.top + 6) : 0, left: box ? Math.max(0, box.left - base.left) : 0, ...(where && source ? sourceLines(source, where.start, where.end) : {}) });
  }
  function keep() {
    if (!review || !writing || !writing.comment.trim()) return;
    const { comment, quote, startLine, endLine } = writing;
    review.add({ artifactName: detail.name, quote, comment: comment.trim(), ...(startLine ? { startLine, endLine } : {}) });
    setWriting(undefined);
    window.getSelection()?.removeAllRanges();
  }
  return (
    <details className="tool-activity artifact" data-review={detail.review ? "" : undefined} data-status={tool.status} open={readable || undefined}>
      <summary className="tool-activity-row">
        <span className="tool-activity-icon" aria-hidden="true"><Icon name="file" size={13} /></span>
        <span className="tool-activity-verb">{label}</span>
        <code className="tool-activity-subject" title={detail.path}>{detail.name}</code>
        <span className="tool-activity-status" title={text.toolStatus[tool.status]}><StateMark state={MARK[tool.status]} /><span className="visually-hidden">{text.toolStatus[tool.status]}</span></span>
      </summary>
      <div className="tool-activity-body artifact-body" ref={bodyRef}>
        {detail.summary && <p className="artifact-summary">{detail.summary}</p>}
        {source !== undefined
          ? <div className="artifact-document" onMouseUp={choose} ref={documentRef}><RichMessage onOpenReference={onOpenReference} sourcePositions={commenting} workspacePath={workspacePath}>{readable ? source : asCode(detail.name, source)}</RichMessage></div>
          : !running && <small className="tool-activity-note">{text.documentUnread}</small>}
        {detail.content?.omittedBytes ? <small className="tool-activity-note">{text.documentCut}</small> : null}
        {/* Kept on the selection: pressing it must not clear the words chosen. */}
        {commenting && chosen && !writing && <button className="button secondary compact artifact-comment-start" onClick={() => { setWriting({ ...chosen, comment: "" }); setChosen(undefined); }}
          onMouseDown={(event) => event.preventDefault()} style={{ top: chosen.top, left: chosen.left }} type="button">{words.comment}</button>}
        {commenting && writing && <div aria-label={words.comment} className="artifact-comment-popover" role="group" style={{ top: writing.top, left: writing.left }}>
          <p className="artifact-review-quote" title={writing.quote}>“{writing.quote}”</p>
          <textarea aria-label={words.comment} autoFocus onChange={(event) => setWriting({ ...writing, comment: event.target.value })}
            onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); setWriting(undefined); } else if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) { event.preventDefault(); keep(); } }}
            placeholder={words.commentPlaceholder} value={writing.comment} />
          <div className="extension-management-actions">
            <button className="button ghost compact" onClick={() => setWriting(undefined)} type="button">{words.cancel}</button>
            <button className="button secondary compact" disabled={!writing.comment.trim()} onClick={keep} type="button">{words.comment}</button>
          </div>
        </div>}
        {detail.review && tool.status === "completed" && <div className="artifact-review">
          <p>{commenting ? words.hint : text.documentReviewHint}</p>
          {commenting && own > 0 && <small className="tool-activity-note">{words.waiting(own)}</small>}
          {/* The server's own app has a Proceed button here: its approval of the
              document, which a conversation that takes reviews sends as such;
              elsewhere a reply in words was measured to be taken as it, and the model asks for that button. */}
          {onReply && <button className="button primary compact" type="button" onClick={() => review ? review.approve(detail.name) : onReply("Proceed")}>{text.proceedWithPlan}</button>}
        </div>}
      </div>
    </details>
  );
}
