import { useCallback, useState } from "react";

import { DiffContent, type DiffLinePick } from "./DiffContent";
import type { Feedback } from "./feedback";
import { languageForPath } from "./highlight";
import type { DiscardGitHunkParams } from "./generated/DiscardGitHunkParams";
import type { GitDiffHunk } from "./generated/GitDiffHunk";
import type { MutateGitHunkParams } from "./generated/MutateGitHunkParams";
import type { MutateGitParams } from "./generated/MutateGitParams";
import type { MutateGitResponse } from "./generated/MutateGitResponse";
import type { ReadGitDiffResponse } from "./generated/ReadGitDiffResponse";
import type { SessionId } from "./generated/SessionId";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";

type Pending = { hunk: GitDiffHunk; action: "move" | "revert" };
/** Lines of one hunk chosen for a comment, on one side. */
type Picked = { hunk: string; layer: GitDiffHunk["layer"]; side: "old" | "new"; start: number; end: number };

/**
 * A hunk's lines on one side, by their one-based numbers there, without the
 * diff's own prefix: what a diff comment quotes, exactly as the service
 * checks it.
 */
export function hunkSideLines(patch: string, side: "old" | "new"): Map<number, string> {
  const lines = new Map<number, string>();
  let oldLine = 0, newLine = 0;
  for (const line of patch.split("\n")) {
    const header = line.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
    if (header) { oldLine = Number(header[1]); newLine = Number(header[2]); continue; }
    if (line.startsWith("\\")) continue;
    if (line.startsWith("+")) { if (side === "new") lines.set(newLine, line.slice(1)); newLine += 1; }
    else if (line.startsWith("-")) { if (side === "old") lines.set(oldLine, line.slice(1)); oldLine += 1; }
    else if (line.startsWith(" ")) { lines.set(side === "new" ? newLine : oldLine, line.slice(1)); oldLine += 1; newLine += 1; }
  }
  return lines;
}

/**
 * A file's diff hunk by hunk: a working-tree hunk can be staged or reverted,
 * a staged one unstaged, each after a review of exactly that hunk. A revert takes back only that hunk against the revision reviewed, leaving the
 * file's other hunks and its staged copy as they are, and can be undone
 * from here until the next destructive Git action.
 */
export function GitDiffReview({ diff, onError, onMutated, sessionId, feedback, workspacePath }: {
  diff: ReadGitDiffResponse;
  onError: (cause: unknown) => void;
  onMutated: () => void;
  sessionId: SessionId;
  /** The conversation's comments to send: a line or lines of a hunk can be commented. */
  feedback?: Feedback;
  /** The folder `git.readDiff` read, when the diff does not name its repository. */
  workspacePath?: string;
}) {
  const uiText = useUiText();
  const [picked, setPicked] = useState<Picked>();
  const [comment, setComment] = useState("");
  const [commenting, setCommenting] = useState(false);
  const pickLine = (hunk: GitDiffHunk, pick: DiffLinePick, extend: boolean) => {
    const key = `${hunk.layer}:${hunk.id}`;
    setPicked((current) => extend && current && current.hunk === key && current.side === pick.side
      ? { ...current, start: Math.min(current.start, pick.line), end: Math.max(current.end, pick.line) }
      : { hunk: key, layer: hunk.layer, side: pick.side, start: pick.line, end: pick.line });
  };
  async function addComment(hunk: GitDiffHunk) {
    if (!feedback || !picked || !comment.trim()) return;
    const lines = hunkSideLines(hunk.patch, picked.side);
    const chosen: string[] = [];
    for (let line = picked.start; line <= picked.end; line += 1) chosen.push(lines.get(line) ?? "");
    setCommenting(true);
    try {
      await feedback.add({ type: "diff", repository: diff.repository ?? workspacePath ?? "", path: diff.path, revision: diff.revision, layer: picked.layer, side: picked.side, start_line: picked.start, end_line: picked.end },
        chosen.join("\n"), comment.trim());
      setPicked(undefined); setComment("");
    } catch { /* the tray says why; the comment stays */ } finally { setCommenting(false); }
  }
  const [pending, setPending] = useState<Pending>();
  const [mutating, setMutating] = useState(false);
  // The repository as the last revert left it, while its undo is there.
  const [reverted, setReverted] = useState<{ revision: string; undo: boolean }>();
  const close = useCallback(() => { if (!mutating) setPending(undefined); }, [mutating]);
  const reviewRef = useModalBehavior(Boolean(pending), close, pending?.hunk.id);

  // A change in a project of several repositories goes to the diff's own.
  const inRepository = diff.repository ? { repository: diff.repository } : {};
  async function confirm() {
    if (!pending) return;
    setMutating(true);
    try {
      if (pending.action === "revert") {
        const params: DiscardGitHunkParams = { sessionId, ...inRepository, expectedRevision: diff.revision, path: diff.path, hunkId: pending.hunk.id };
        const response = await callAgentd<MutateGitResponse>("git.discardHunk", params);
        setReverted({ revision: response.status.revision, undo: response.undoAvailable });
      } else {
        const params: MutateGitHunkParams = { sessionId, ...inRepository, expectedRevision: diff.revision, path: diff.path, layer: pending.hunk.layer, hunkId: pending.hunk.id };
        await callAgentd<MutateGitResponse>("git.mutateHunk", params);
      }
      setPending(undefined);
      onMutated();
    } catch (cause) {
      onError(cause);
      onMutated();
    } finally { setMutating(false); }
  }

  async function undo() {
    if (!reverted) return;
    setMutating(true);
    try {
      const params: MutateGitParams = { sessionId, ...inRepository, expectedRevision: reverted.revision, kind: "undo_destructive", paths: [] };
      await callAgentd<MutateGitResponse>("git.mutate", params);
      setReverted(undefined);
      onMutated();
    } catch (cause) {
      setReverted(undefined);
      onError(cause);
      onMutated();
    } finally { setMutating(false); }
  }

  const notice = reverted && <div className="git-notice git-hunk-notice" role="status">
    <span>{uiText.git.hunkReverted(diff.path)}</span>
    {reverted.undo && <button disabled={mutating} onClick={() => void undo()} type="button">{uiText.git.undoRevert}</button>}
  </div>;
  if (diff.hunks.length === 0) return <>
    {notice}
    {diff.patch ? <DiffContent language={languageForPath(diff.path)} patch={diff.patch} /> : <div className="file-state">{uiText.workspaceBrowser.noTextDiff}</div>}
  </>;
  const revert = pending?.action === "revert";
  return <div className="git-hunk-review">
    {notice}
    {diff.hunks.map((hunk) => <section className="git-hunk" key={`${hunk.layer}:${hunk.id}`}>
      <header>
        <span>{hunk.layer === "unstaged" ? uiText.git.unstagedHunk : uiText.git.stagedHunk}</span>
        <code>{hunk.header}</code>
        <span className="git-hunk-actions">
          <button onClick={() => setPending({ hunk, action: "move" })} type="button">{hunk.layer === "unstaged" ? uiText.git.reviewStageHunk : uiText.git.reviewUnstageHunk}</button>
          {hunk.layer === "unstaged" && <button onClick={() => setPending({ hunk, action: "revert" })} type="button">{uiText.git.reviewRevertHunk}</button>}
        </span>
      </header>
      <DiffContent language={languageForPath(diff.path)} patch={hunk.patch}
        onPickLine={feedback ? (pick, extend) => pickLine(hunk, pick, extend) : undefined}
        pickLabel={uiText.feedback.pickLine}
        picked={picked?.hunk === `${hunk.layer}:${hunk.id}` ? picked : undefined} />
      {feedback && picked?.hunk === `${hunk.layer}:${hunk.id}` && <div className="diff-comment" role="group" aria-label={uiText.feedback.annotate}>
        <small>{`${diff.path}:${picked.start}${picked.end > picked.start ? `-${picked.end}` : ""}`} · {picked.side === "new" ? uiText.feedback.newSide : uiText.feedback.oldSide}</small>
        <textarea aria-label={uiText.feedback.comment} autoFocus onChange={(event) => setComment(event.target.value)}
          onKeyDown={(event) => { if (event.key === "Escape") setPicked(undefined); if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) void addComment(hunk); }}
          placeholder={uiText.feedback.commentPlaceholder} rows={2} value={comment} />
        <div className="answer-comment-actions">
          <small>{uiText.feedback.extendHint}</small>
          <button className="button ghost compact" onClick={() => { setPicked(undefined); setComment(""); }} type="button">{uiText.feedback.cancel}</button>
          <button className="button primary compact" disabled={commenting || !comment.trim()} onClick={() => void addComment(hunk)} type="button">{uiText.feedback.add}</button>
        </div>
      </div>}
    </section>)}
    {pending && <div aria-label={revert ? uiText.git.confirmRevertHunk : uiText.git.confirmHunk} aria-modal="true" className="git-confirm" ref={reviewRef} role="dialog" tabIndex={-1}><div>
      <strong>{revert ? uiText.git.confirmRevertHunk : uiText.git.confirmHunk}</strong>
      <p>{uiText.git.revalidate(diff.revision)}</p>
      {revert && <p>{uiText.git.revertHunkReview}</p>}
      {revert ? <pre>{pending.hunk.patch}</pre> : <code>{pending.hunk.header}</code>}
      <div>
        <button disabled={mutating} onClick={close} type="button">{uiText.common.cancel}</button>
        <button className="primary" disabled={mutating} onClick={() => void confirm()} type="button">{mutating ? uiText.git.applying : revert ? uiText.git.revertHunk : pending.hunk.layer === "unstaged" ? uiText.git.stageHunk : uiText.git.unstageHunk}</button>
      </div>
    </div></div>}
  </div>;
}
