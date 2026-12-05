import { useState } from "react";

import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { serviceMessage } from "./serviceText";

/**
 * `/cd` to a folder that belongs to no project: the service moves the
 * conversation there only once it is added as one (`addProject`, its -32055),
 * so the person is asked first. Their answer sends the move again; a refusal
 * then is said here, and the dialog stays.
 */
export function DirectoryProjectDialog({ path, onClose, onConfirm }: {
  /** The folder as the conversation's service names it. */
  path: string;
  onClose: () => void;
  /** Add the folder as a project and move there; a refusal is thrown. */
  onConfirm: () => Promise<void>;
}) {
  const text = useUiText().directory;
  const common = useUiText().common;
  const locale = useLocale();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const dialogRef = useModalBehavior(true, () => { if (!busy) onClose(); });

  async function confirm() {
    if (busy) return;
    setBusy(true);
    setError(undefined);
    try {
      await onConfirm();
      onClose();
    } catch (cause) {
      setError(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="dialog-backdrop" role="presentation" onClick={() => { if (!busy) onClose(); }}>
      <div aria-labelledby="directory-project-title" aria-modal="true" className="approval-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <span className="kicker">{text.askKicker}</span>
        <h2 id="directory-project-title">{text.askTitle}</h2>
        <p><code>{path}</code></p>
        <p>{text.askBody}</p>
        {error && <p role="alert">{error}</p>}
        <div className="approval-actions">
          <button className="button primary" disabled={busy} onClick={() => void confirm()} type="button">{busy ? text.working : text.askConfirm}</button>
          <button className="button ghost" disabled={busy} onClick={onClose} type="button">{common.cancel}</button>
        </div>
      </div>
    </div>
  );
}
