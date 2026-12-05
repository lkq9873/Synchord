import { useId, useState, type DragEvent, type KeyboardEvent, type ReactNode } from "react";

import { Icon, type IconName } from "./Icon";
import { useUiText } from "./locale";

/** A heading conversations can be dropped on, and one that can itself be moved (a section's). */
export interface GroupDrag {
  /** Something droppable is over it now. */
  over?: boolean;
  /** A section dragged over this one goes before it. */
  before?: boolean;
  onDragOver?: (event: DragEvent<HTMLElement>) => void;
  onDragLeave?: (event: DragEvent<HTMLElement>) => void;
  onDrop?: (event: DragEvent<HTMLElement>) => void;
  /** Present when the heading itself can be dragged. */
  onDragStart?: (event: DragEvent<HTMLElement>) => void;
  onDragEnd?: () => void;
  /** Alt with an arrow moves it, for whoever does not drag. */
  onKeyDown?: (event: KeyboardEvent<HTMLElement>) => void;
}

export function ConversationProjectGroup({ label, path, place, icon, extraFolders = [], count, searching, disabled, onCreate, onEdit, onRemove, editLabel, removeLabel, drag, emptyText, children }: {
  label: string;
  path?: string;
  /** Where the project runs, said where the list holds both sides: Windows or WSL. */
  place?: string;
  /** In place of the folder (a project) or the chevron (any other heading). */
  icon?: IconName;
  /** The project's folders besides `path`, which new conversations take along. */
  extraFolders?: readonly string[];
  count: number;
  searching: boolean;
  disabled: boolean;
  onCreate?: () => void;
  /** The project's name and folders. */
  onEdit?: () => void;
  /** Take the project off the list; with conversations, the caller asks first. */
  onRemove?: () => void;
  /** What the edit and remove buttons say, when the heading is not a project's. */
  editLabel?: string;
  removeLabel?: string;
  drag?: GroupDrag;
  /** Said when it holds nothing, in place of the empty project's words. */
  emptyText?: string;
  children: ReactNode;
}) {
  const text = useUiText();
  const contentId = useId();
  const [collapsed, setCollapsed] = useState(false);
  const expanded = searching || !collapsed;
  const classes = ["conversation-project-group", drag?.over ? "drop-over" : "", drag?.before ? "drop-before" : ""].filter(Boolean).join(" ");
  return <section className={classes} onDragLeave={drag?.onDragLeave} onDragOver={drag?.onDragOver} onDrop={drag?.onDrop}>
    <div className="conversation-project-heading">
      <button aria-controls={contentId} aria-expanded={expanded} className="conversation-project-toggle" draggable={Boolean(drag?.onDragStart) || undefined}
        onClick={() => setCollapsed((value) => !value)} onDragEnd={drag?.onDragEnd} onDragStart={drag?.onDragStart} onKeyDown={drag?.onKeyDown}
        title={[path ?? label, ...extraFolders].join("\n")} type="button">
        <Icon name={icon ?? (path ? "folder" : "chevron")} size={15} /><span>{label}</span>{place && <em className="project-place">{place}</em>}{extraFolders.length > 0 && <em aria-label={text.workspaceHome.moreFolders(extraFolders.length)} className="project-more-folders">+{extraFolders.length}</em>}<small>{count}</small><Icon name="chevron" size={12} />
      </button>
      <span className="conversation-project-actions">
        {onEdit && !searching && <button aria-label={editLabel ?? text.workspaceHome.editProject(label)} className="icon-button small" disabled={disabled} onClick={onEdit} title={editLabel ?? text.workspaceHome.editProject(label)} type="button"><Icon name="pencil" size={13} /></button>}
        {onRemove && !searching && <button aria-label={removeLabel ?? text.workspaceHome.removeProject(label)} className="icon-button small" disabled={disabled} onClick={onRemove} title={removeLabel ?? text.workspaceHome.removeProject(label)} type="button"><Icon name="close" size={13} /></button>}
        {onCreate && <button aria-label={text.workspaceHome.newInProject(label)} className="icon-button small" disabled={disabled} onClick={onCreate} title={text.workspaceHome.newInProject(label)} type="button"><Icon name="plus" size={14} /></button>}
      </span>
    </div>
    <div className="conversation-project-sessions" hidden={!expanded} id={contentId}>{children}{count === 0 && <p className="project-empty">{emptyText ?? text.workbench.noSavedSessions}</p>}</div>
  </section>;
}
