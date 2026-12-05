import type { WebContents } from "electron";

import type { PanelShortcut } from "../../src/desktopHostContract";

type Keystroke = Pick<Electron.Input, "type" | "key" | "control" | "meta" | "shift" | "alt">;

/**
 * The panel's own chords: Ctrl/Cmd+Shift+B for a new tab, +F for the
 * full view. Nothing else is the panel's; every other key stays the page's.
 */
export function panelShortcut(input: Keystroke): PanelShortcut | undefined {
  if (input.type !== "keyDown" || !(input.control || input.meta) || !input.shift || input.alt) return undefined;
  const key = input.key.toLowerCase();
  return key === "b" ? "new-tab" : key === "f" ? "full-view" : undefined;
}

/**
 * Hands the panel's chords back from a page drawn in the panel. A native page
 * has the keyboard while it is focused, so the workbench's document never
 * sees these keys; the page's `before-input-event` is the only place to catch
 * them.
 */
export function forwardPanelShortcuts(contents: WebContents, send: (action: PanelShortcut) => void): void {
  contents.on("before-input-event", (event, input) => {
    const action = panelShortcut(input);
    if (!action) return;
    event.preventDefault();
    send(action);
  });
}
