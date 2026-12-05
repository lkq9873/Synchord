import { useState } from "react";

import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";

/**
 * Clearing what the panel's web pages keep, asked before it is done:
 * every sign-in, site data, the cache and the history go, and only these
 * pages' -- the vendors' web apps and the Agent's browser keep theirs.
 */
export function ClearBrowsingDataDialog({ onCancel, onConfirm }: { onCancel: () => void; onConfirm: () => Promise<void> }) {
  const uiText = useUiText();
  const text = uiText.tabs;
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
      <div aria-labelledby="clear-browsing-data-title" aria-modal="true" className="approval-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="clear-browsing-data-title">{text.clearDataTitle}</h2>
        <p>{text.clearDataBody}</p>
        <div className="approval-actions">
          <button className="button danger" disabled={busy} onClick={() => void confirm()} type="button">{text.clearDataConfirm}</button>
          <button className="button ghost" disabled={busy} onClick={onCancel} type="button">{uiText.common.cancel}</button>
        </div>
      </div>
    </div>
  );
}
