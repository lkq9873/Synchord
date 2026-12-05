import { useEffect, useState } from "react";

import type { RewindConversationResponse } from "./generated/RewindConversationResponse";
import type { RewindFilesResponse } from "./generated/RewindFilesResponse";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";
import { serviceMessage } from "./serviceText";

/** Claude Code's own word for a message with no checkpoint, which the dialog says better in its own. */
const NO_CHECKPOINT: ReadonlySet<string> = new Set(["No file checkpoint found for this message."]);

/** Files listed before the rest are counted. */
const FILES_SHOWN = 8;

type Preview = RewindFilesResponse | "loading" | { failed: string };

/**
 * Go back to before one of the user's messages. The Agent's file checkpoints
 * (Claude Code's, Grok Build's rewind points) put the workspace's files back
 * as they were then; Codex keeps none, and its files stay as they are. An
 * Agent that rewinds its conversation in place (Claude Code's
 * `rewind_conversation`, Grok Build's, Codex's `thread/revert`) forgets the
 * message and everything after it,
 * as its own `/rewind` does: the record keeps those turns, folded, and the
 * message goes back into the composer. The conversation can also continue
 * from that point as a new one, the original kept as it is. What a restore
 * would change is read first and shown before anything changes.
 */
export function RewindDialog({ sessionId, turnId, message, canContinue, rewindsInPlace = false, keepsFiles, onClose, onContinue, onRewound }: {
  sessionId: string;
  turnId: string;
  /** The message, so it is plain which one. */
  message: string;
  /** Whether there is an earlier turn to continue from; the first message has none. */
  canContinue: boolean;
  /** Whether the Agent rewinds its conversation in place. */
  rewindsInPlace?: boolean;
  /** The Agent, when it keeps no file checkpoints (Codex): files are left as they are. */
  keepsFiles?: string;
  onClose: () => void;
  /**
   * Continue from before the message: a new conversation, the message back
   * in its composer. A refusal is thrown, so the dialog stays and says it.
   */
  onContinue: () => Promise<void>;
  /** The conversation went back to before the message, which is given back. */
  onRewound?: (prefill: string) => void;
}) {
  const text = useUiText().rewind;
  const locale = useLocale();
  const words = (said: string) => serviceMessage(locale, said);
  const dialogRef = useModalBehavior(true, onClose);
  const [preview, setPreview] = useState<Preview>("loading");
  const [busy, setBusy] = useState<"restore" | "continue" | "rewind">();
  const [error, setError] = useState<string>();
  /** Restored, but for this many links the Agent left as they were. */
  const [skipped, setSkipped] = useState<number>();
  useEffect(() => {
    if (keepsFiles) {
      setPreview({ canRewind: false, filesChanged: [] });
      return;
    }
    let live = true;
    callAgentd<RewindFilesResponse>("session.rewindFiles", { sessionId, turnId, dryRun: true })
      .then((value) => { if (live) setPreview(value); })
      .catch((cause) => { if (live) setPreview({ failed: String(cause) }); });
    return () => { live = false; };
  }, [sessionId, turnId, keepsFiles]);
  const answered = typeof preview === "object" && "canRewind" in preview ? preview : undefined;
  const files = answered?.canRewind ? answered.filesChanged : [];
  // Grok Build names the files changed since it wrote them: a restore overwrites those changes.
  const changedOutside = answered?.canRewind ? answered.changedOutside ?? [] : [];
  // Antigravity restores files only as it rewinds the conversation (RevertToCascadeStep).
  const together = Boolean(answered?.withConversationOnly);

  async function act(then?: "continue" | "rewind") {
    if (busy) return;
    setBusy(then ?? "restore");
    setError(undefined);
    try {
      // Restored once; continuing afterwards does not restore again. An Agent
      // that restores only with the conversation does it in the rewind itself.
      // Beside a rewind in place, continuing in a new conversation leaves the
      // files as they are: its button names no restore, and "Restore files"
      // is beside it for whoever wants both.
      if (files.length && skipped === undefined && !together && !(then === "continue" && rewindsInPlace)) {
        const done = await callAgentd<RewindFilesResponse>("session.rewindFiles", { sessionId, turnId, dryRun: false });
        // Nothing restored is a failure, whatever the answer's shape.
        if (!done.canRewind) throw new Error(done.error ?? text.noCheckpoint);
        // Some files left as they were: said, and the next step is the user's.
        if (done.skipped) {
          setSkipped(done.skipped);
          return;
        }
      }
      if (then === "continue") await onContinue();
      if (then === "rewind") {
        const done = await callAgentd<RewindConversationResponse>("session.rewindConversation", together && files.length ? { sessionId, turnId, restoreFiles: true } : { sessionId, turnId });
        onRewound?.(done.prefill ?? message);
      }
      onClose();
    } catch (cause) {
      setError(words(cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setBusy(undefined);
    }
  }

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="rewind-dialog-title" aria-modal="true" className="rewind-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="rewind-dialog-title">{text.title}</h2>
        <blockquote className="rewind-message" title={message}>{message}</blockquote>
        {preview === "loading" && <p className="rewind-note">{text.loading}</p>}
        {typeof preview === "object" && "failed" in preview && <p role="alert">{text.failed(preview.failed)}</p>}
        {keepsFiles ? <p className="rewind-note">{text.keepsFiles(keepsFiles)}</p>
          // Why not, in the service's words where they say more than "no checkpoint": a message
          // sent in another folder names the folder to go back to (Claude Code, after /cd).
          : answered && !answered.canRewind && <p className="rewind-note">{answered.error && !NO_CHECKPOINT.has(answered.error) ? words(answered.error) : text.noCheckpoint}</p>}
        {answered?.canRewind && !files.length && <p className="rewind-note">{text.none}</p>}
        {files.length > 0 && <>
          <p>{text.files(files.length)}</p>
          <ul className="rewind-files">
            {files.slice(0, FILES_SHOWN).map((file) => <li key={file}><code>{file}</code></li>)}
            {files.length > FILES_SHOWN && <li>{text.more(files.length - FILES_SHOWN)}</li>}
          </ul>
          {answered?.insertions !== undefined && answered.deletions !== undefined && <small>{text.lines(answered.insertions, answered.deletions)}</small>}
        </>}
        {changedOutside.length > 0 && <div className="rewind-changed-outside" role="note">
          <p>{text.changedOutside(changedOutside.length)}</p>
          <ul className="rewind-files">
            {changedOutside.slice(0, FILES_SHOWN).map((file) => <li key={file}><code>{file}</code></li>)}
            {changedOutside.length > FILES_SHOWN && <li>{text.more(changedOutside.length - FILES_SHOWN)}</li>}
          </ul>
        </div>}
        {files.length > 0 && <p className="rewind-note">{together ? text.togetherHint : text.restoreHint}</p>}
        {rewindsInPlace && <p className="rewind-note">{text.rewindHint}</p>}
        {canContinue && <p className="rewind-note">{rewindsInPlace ? text.newConversationHint : text.continueHint}</p>}
        {error && <p role="alert">{error}</p>}
        {skipped !== undefined && <p role="status">{text.skipped(skipped)}</p>}
        <div className="rewind-actions">
          <button className="button ghost" disabled={Boolean(busy)} onClick={onClose} type="button">{skipped !== undefined ? text.close : text.cancel}</button>
          {files.length > 0 && skipped === undefined && !together && <button className="button ghost" disabled={Boolean(busy)} onClick={() => void act()} type="button">{busy === "restore" ? text.working : text.restore}</button>}
          {canContinue && preview !== "loading" && <button className={rewindsInPlace ? "button ghost" : "button primary"} disabled={Boolean(busy)} onClick={() => void act("continue")} type="button">
            {busy === "continue" ? text.working : rewindsInPlace ? text.newConversation : files.length && skipped === undefined && !together ? text.restoreAndContinue : text.continueOnly}
          </button>}
          {rewindsInPlace && preview !== "loading" && <button className="button primary" disabled={Boolean(busy)} onClick={() => void act("rewind")} type="button">
            {busy === "rewind" ? text.working : files.length && skipped === undefined ? text.restoreAndRewind : text.rewindHere}
          </button>}
        </div>
      </div>
    </div>
  );
}
