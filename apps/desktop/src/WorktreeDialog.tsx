import { Icon } from "./Icon";
import type { DurableSession } from "./generated/DurableSession";
import { WorktreeManager } from "./WorktreeManager";
import { useModalBehavior } from "./modalBehavior";
import { useUiText } from "./locale";

/**
 * Worktree management, given room to be read.
 *
 * `WorktreeManager` used to render inside the workspace picker's dropdown,
 * which is `position: absolute; left: 0; right: 0` — so it was locked to the
 * left rail's width, around 236px. Each of its rows carries a branch name, a
 * clean/dirty state, the Agents that have run there, a live-session count, and
 * two action buttons. None of that fits, and the dropdown clipped whatever
 * overflowed because it sets `overflow: hidden` with no `max-height`.
 *
 * The deeper problem was not the width. Choosing a workspace happens every time
 * a session starts; creating, reviewing and discarding worktrees is occasional
 * management that opens its own review dialog on top. Putting both in one
 * dropdown made the frequent action navigate around the rare one.
 *
 * This is a defect fix rather than a redesign, so both shells get it.
 */
export function WorktreeDialog({
  onClose,
  onSelect,
  sessions,
  workspacePath,
}: {
  onClose: () => void;
  onSelect: (path: string) => void;
  sessions: DurableSession[];
  workspacePath: string;
}) {
  const uiText = useUiText();
  const dialogRef = useModalBehavior(true, onClose);

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div
        aria-labelledby="worktree-dialog-title"
        aria-modal="true"
        className="worktree-dialog"
        ref={dialogRef}
        role="dialog"
        tabIndex={-1}
        onClick={(event) => event.stopPropagation()}
      >
        <div className="worktree-dialog-heading">
          <div>
            <span className="kicker">{uiText.worktrees.title}</span>
            <h2 id="worktree-dialog-title">{uiText.workspacePicker.worktreesFor(workspacePath)}</h2>
          </div>
          {/* `Icon` lives inside App.tsx and is not exported, so component
              files fall back to a glyph. AgentSettingsDialog already does
              exactly this; matching it beats inventing a second convention. */}
          <button
            aria-label={uiText.common.close}
            className="dialog-close"
            onClick={onClose}
            title={uiText.common.close}
            type="button"
          >
            <Icon name="close" size={14} />
          </button>
        </div>
        <WorktreeManager
          // Selecting a worktree is choosing a workspace, which is what the
          // dialog was opened from — so it closes rather than leaving the
          // reader to dismiss a dialog whose job is done.
          onSelect={(path) => {
            onSelect(path);
            onClose();
          }}
          sessions={sessions}
          workspacePath={workspacePath}
        />
      </div>
    </div>
  );
}
