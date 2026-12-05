import type { ContextMenuParams, MenuItemConstructorOptions } from "electron";

/**
 * The right-click menu of the workbench's own text (a right click in the message box offered nothing, as a browser would):
 * in a text field the usual editing, on selected text Copy, on a link Copy
 * Link. The page's own menus (a conversation row's, a file's) prevent the
 * browser's, so this never stands in front of them.
 */
export interface EditMenuLabels {
  undo: string;
  redo: string;
  cut: string;
  copy: string;
  paste: string;
  delete: string;
  selectAll: string;
  copyLink: string;
}

export const DEFAULT_EDIT_MENU_LABELS: EditMenuLabels = {
  undo: "Undo", redo: "Redo", cut: "Cut", copy: "Copy", paste: "Paste", delete: "Delete", selectAll: "Select All", copyLink: "Copy Link",
};

const KEYS = Object.keys(DEFAULT_EDIT_MENU_LABELS) as (keyof EditMenuLabels)[];

/** The menu's words: one short line each, all of them. */
export function validEditMenuLabels(value: unknown): value is EditMenuLabels {
  if (!value || typeof value !== "object") return false;
  const labels = value as Record<string, unknown>;
  return KEYS.every((key) => typeof labels[key] === "string" && (labels[key] as string).length > 0 && (labels[key] as string).length <= 40 && !/[\u0000-\u001f]/.test(labels[key] as string));
}

export function editMenuTemplate(
  params: Pick<ContextMenuParams, "isEditable" | "editFlags" | "selectionText" | "linkURL">,
  labels: EditMenuLabels,
  copyText: (text: string) => void,
): MenuItemConstructorOptions[] {
  const flags = params.editFlags;
  if (params.isEditable) {
    return [
      { role: "undo", label: labels.undo, enabled: flags.canUndo },
      { role: "redo", label: labels.redo, enabled: flags.canRedo },
      { type: "separator" },
      { role: "cut", label: labels.cut, enabled: flags.canCut },
      { role: "copy", label: labels.copy, enabled: flags.canCopy },
      { role: "paste", label: labels.paste, enabled: flags.canPaste },
      { role: "delete", label: labels.delete, enabled: flags.canDelete },
      { type: "separator" },
      { role: "selectAll", label: labels.selectAll, enabled: flags.canSelectAll },
    ];
  }
  const items: MenuItemConstructorOptions[] = [];
  if (params.linkURL) items.push({ label: labels.copyLink, click: () => copyText(params.linkURL) });
  if (params.selectionText.trim()) items.push({ role: "copy", label: labels.copy });
  return items;
}
