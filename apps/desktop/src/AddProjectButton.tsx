import { Icon } from "./Icon";
import { useUiText } from "./locale";

/**
 * The sidebar's New project button: it opens the New project card, which
 * asks which side the folders are on when both services run (after Codex desktop's), in place of the short menu it had.
 */
export function AddProjectButton({ disabled, onAdd }: { disabled: boolean; onAdd: () => void }) {
  const label = useUiText().workspaceHome.newProject.title;
  return <button aria-label={label} className="icon-button small section-add-project" disabled={disabled} onClick={onAdd} title={label} type="button"><Icon name="folderPlus" size={14} /></button>;
}
