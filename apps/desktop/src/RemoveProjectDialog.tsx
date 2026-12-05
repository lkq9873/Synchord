import { useState } from "react";

import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";

/**
 * Removing a project that still has conversations (a
 * project could not be deleted). Its conversations go with it, archived ones
 * included, after this one confirmation, which says how many and whether any
 * is running. Only Synchord's records go: the folder is never touched, and
 * each Agent keeps its own history of the conversations.
 */
export function RemoveProjectDialog({ name, path, conversations, running, onCancel, onConfirm }: {
  name: string;
  path: string;
  conversations: number;
  running: number;
  onCancel: () => void;
  onConfirm: () => Promise<void>;
}) {
  const uiText = useUiText();
  const text = uiText.workspaceHome;
  const [busy, setBusy] = useState(false);
  const dismiss = () => { if (!busy) onCancel(); };
  const dialogRef = useModalBehavior(true, dismiss);

  async function confirm() {
    setBusy(true);
    try {
      await onConfirm();
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="dialog-backdrop" role="presentation" onClick={dismiss}>
      <div aria-labelledby="remove-project-title" aria-modal="true" className="approval-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <span className="kicker">{text.removeProjectKicker}</span>
        <h2 id="remove-project-title" title={path}>{text.removeProjectTitle(name)}</h2>
        <p>{text.removeProjectBody(conversations)}{running > 0 ? ` ${text.removeProjectRunning(running)}` : ""}</p>
        <p>{text.removeProjectKeeps}</p>
        <div className="approval-actions">
          <button className="button danger" disabled={busy} onClick={() => void confirm()} type="button">{busy ? text.removingProject : text.removeProjectConfirm}</button>
          <button className="button ghost" disabled={busy} onClick={onCancel} type="button">{uiText.common.cancel}</button>
        </div>
      </div>
    </div>
  );
}
