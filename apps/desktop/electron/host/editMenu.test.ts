import { describe, expect, it, vi } from "vitest";

import { DEFAULT_EDIT_MENU_LABELS, editMenuTemplate, validEditMenuLabels } from "./editMenu";

const flags = (on: boolean) => ({ canUndo: on, canRedo: on, canCut: on, canCopy: on, canPaste: on, canDelete: on, canSelectAll: on, canEditRichly: false });
const zh = { undo: "撤销", redo: "重做", cut: "剪切", copy: "复制", paste: "粘贴", delete: "删除", selectAll: "全选", copyLink: "复制链接" };

describe("the right-click menu of the workbench's own text", () => {
  it("offers a text field's editing in the reader's words, greyed where it cannot", () => {
    const menu = editMenuTemplate({ isEditable: true, editFlags: { ...flags(false), canPaste: true, canSelectAll: true }, selectionText: "", linkURL: "" }, zh, vi.fn());
    expect(menu.map((item) => item.type === "separator" ? "—" : `${item.label}${item.enabled ? "" : " (off)"}`))
      .toEqual(["撤销 (off)", "重做 (off)", "—", "剪切 (off)", "复制 (off)", "粘贴", "删除 (off)", "—", "全选"]);
    expect(menu.filter((item) => item.role).map((item) => item.role)).toEqual(["undo", "redo", "cut", "copy", "paste", "delete", "selectAll"]);
  });

  it("copies selected text, copies a link, and offers nothing over plain page", () => {
    const copied = vi.fn();
    expect(editMenuTemplate({ isEditable: false, editFlags: flags(true), selectionText: "  some words ", linkURL: "" }, zh, copied).map((item) => item.label)).toEqual(["复制"]);
    const link = editMenuTemplate({ isEditable: false, editFlags: flags(false), selectionText: "", linkURL: "https://example.com/a" }, zh, copied);
    expect(link.map((item) => item.label)).toEqual(["复制链接"]);
    (link[0].click as () => void)();
    expect(copied).toHaveBeenCalledWith("https://example.com/a");
    expect(editMenuTemplate({ isEditable: false, editFlags: flags(false), selectionText: " ", linkURL: "" }, zh, copied)).toEqual([]);
  });

  it("takes the menu's words only whole and short", () => {
    expect(validEditMenuLabels(zh)).toBe(true);
    expect(validEditMenuLabels(DEFAULT_EDIT_MENU_LABELS)).toBe(true);
    expect(validEditMenuLabels({ ...zh, paste: "" })).toBe(false);
    expect(validEditMenuLabels({ ...zh, selectAll: undefined })).toBe(false);
    expect(validEditMenuLabels({ ...zh, cut: "x".repeat(41) })).toBe(false);
  });
});
