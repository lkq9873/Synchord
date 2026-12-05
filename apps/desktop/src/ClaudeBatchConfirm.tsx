import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";

/**
 * Before Claude Code's `/batch` is sent (2.1.329: "execute it in parallel
 * across 5–30 isolated worktree agents that each open a PR"): what it starts,
 * what it costs and where its pull requests go, said once, with the person's
 * answer. The person chose to have it; it had been held back for
 * want of exactly this.
 */
export function ClaudeBatchConfirm({ onRun, onCancel }: { onRun: () => void; onCancel: () => void }) {
  const text = useUiText().batchConfirm;
  const dialogRef = useModalBehavior(true, onCancel);
  return (
    <div className="dialog-backdrop" role="presentation" onClick={onCancel}>
      <div aria-labelledby="batch-confirm-title" aria-modal="true" className="approval-dialog batch-confirm" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="batch-confirm-title">{text.title}</h2>
        <p>{text.body}</p>
        <div className="approval-actions">
          <button className="button primary" onClick={onRun} type="button">{text.run}</button>
          <button className="button ghost" onClick={onCancel} type="button">{text.cancel}</button>
        </div>
      </div>
    </div>
  );
}
