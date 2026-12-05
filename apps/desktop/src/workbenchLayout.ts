export type WorkbenchRail = "left" | "right";
export type WorkbenchPanelHome = "left" | "right" | "bottom";
export type WorkbenchPanelId = "navigation" | "inspector" | "file_tree" | "recent_files" | "terminal";
export type WorkbenchPreset = "default" | "file_focus";

export interface WorkbenchPanel {
  id: WorkbenchPanelId;
  home: WorkbenchPanelHome;
  size: number;
  collapsed: boolean;
}

export interface WorkbenchLayout {
  panels: WorkbenchPanel[];
  preset: WorkbenchPreset;
}

export interface LegacyWorkbenchLayout {
  leftWidth: number;
  rightWidth: number;
  fileTreeWidth: number;
  terminalHeight: number;
  leftCollapsed: boolean;
  rightCollapsed: boolean;
  fileTreeCollapsed: boolean;
  recentFilesCollapsed: boolean;
  terminalCollapsed: boolean;
  fileFocusMode: boolean;
}

export const LEFT_RAIL_MIN_WIDTH = 208;
export const LEFT_RAIL_MAX_WIDTH = 420;
/* 300, down from 360. The dock's narrowest content is three launcher cards,
 * not a file preview -- and the three constants below have to be satisfiable
 * together: left minimum + right minimum + MIN_CONVERSATION_WIDTH must fit
 * inside COMPACT_LAYOUT_BREAKPOINT, or the floor is a promise the fitter
 * cannot keep. 208 + 300 + 560 + 10 = 1078, under the 1080 breakpoint. */
export const RIGHT_RAIL_MIN_WIDTH = 300;
export const RIGHT_RAIL_MAX_WIDTH = 960;
export const FILE_TREE_MIN_WIDTH = 210;
export const FILE_TREE_MAX_WIDTH = 420;
export const FILE_TREE_COLLAPSE_THRESHOLD = 176;
export const TERMINAL_MIN_HEIGHT = 140;
export const TERMINAL_MAX_HEIGHT = 520;
export const TERMINAL_COLLAPSE_THRESHOLD = 96;
export const RAIL_KEYBOARD_STEP = 16;
export const COMPACT_LAYOUT_BREAKPOINT = 1_080;
/**
 * The floor under the transcript column, and it is set by the composer.
 *
 * 420 was too low to be a floor. The composer's action row is a non-wrapping
 * flex line holding a config trigger (up to 230px), a mode trigger, three
 * compact buttons and Send, with six gaps -- about 446px even with the config
 * trigger squeezed. `.composer-wrap` takes at least 18px of padding a side, so
 * 420 left 384px of usable width and the row overflowed. Reported as the right
 * rail covering part of the message box.
 *
 * 560 clears the row and leaves the transcript readable rather than merely
 * possible. `fitRailWidths` protects it by shrinking the rails, so raising it
 * costs rail width in narrow windows -- which is the right trade: the
 * transcript is what the workbench is for.
 */
export const MIN_CONVERSATION_WIDTH = 560;
const RAIL_SEPARATORS_WIDTH = 10;

export const DEFAULT_WORKBENCH_LAYOUT: WorkbenchLayout = {
  panels: [
    { id: "navigation", home: "left", size: 248, collapsed: false },
    // 440, not 620. The old default was sized for the widest thing the dock can
    // hold -- a file preview -- rather than for what it shows by default, which
    // is three launcher cards. On a 1320px window it left the transcript about
    // 450px while the two rails took 868 between them, and the transcript is
    // the thing being read. Reported as too wide. Widen it by dragging, or use
    // the full view (Ctrl+Shift+F), which already exists for exactly that.
    { id: "inspector", home: "right", size: 440, collapsed: true },
    { id: "file_tree", home: "right", size: 260, collapsed: false },
    { id: "recent_files", home: "right", size: 0, collapsed: false },
    { id: "terminal", home: "bottom", size: 260, collapsed: true },
  ],
  preset: "default",
};

export function cloneWorkbenchLayout(layout = DEFAULT_WORKBENCH_LAYOUT): WorkbenchLayout {
  return { panels: layout.panels.map((panel) => ({ ...panel })), preset: layout.preset };
}

export function workbenchPanel(layout: WorkbenchLayout, id: WorkbenchPanelId): WorkbenchPanel {
  const panel = layout.panels.find((candidate) => candidate.id === id);
  if (!panel) throw new Error(`missing workbench panel ${id}`);
  return panel;
}

export function updateWorkbenchPanel(layout: WorkbenchLayout, id: WorkbenchPanelId, patch: Partial<Pick<WorkbenchPanel, "size" | "collapsed">>): WorkbenchLayout {
  return { ...layout, panels: layout.panels.map((panel) => panel.id === id ? { ...panel, ...patch } : panel) };
}

export function legacyWorkbenchLayout(layout: LegacyWorkbenchLayout): WorkbenchLayout {
  return {
    panels: [
      { id: "navigation", home: "left", size: layout.leftWidth, collapsed: layout.leftCollapsed },
      { id: "inspector", home: "right", size: layout.rightWidth, collapsed: layout.rightCollapsed },
      { id: "file_tree", home: "right", size: layout.fileTreeWidth, collapsed: layout.fileTreeCollapsed },
      { id: "recent_files", home: "right", size: 0, collapsed: layout.recentFilesCollapsed },
      { id: "terminal", home: "bottom", size: layout.terminalHeight, collapsed: layout.terminalCollapsed },
    ],
    preset: layout.fileFocusMode ? "file_focus" : "default",
  };
}

export function legacyWorkbenchLayoutView(layout: WorkbenchLayout): LegacyWorkbenchLayout {
  return {
    leftWidth: workbenchPanel(layout, "navigation").size,
    rightWidth: workbenchPanel(layout, "inspector").size,
    fileTreeWidth: workbenchPanel(layout, "file_tree").size,
    terminalHeight: workbenchPanel(layout, "terminal").size,
    leftCollapsed: workbenchPanel(layout, "navigation").collapsed,
    rightCollapsed: workbenchPanel(layout, "inspector").collapsed,
    fileTreeCollapsed: workbenchPanel(layout, "file_tree").collapsed,
    recentFilesCollapsed: workbenchPanel(layout, "recent_files").collapsed,
    terminalCollapsed: workbenchPanel(layout, "terminal").collapsed,
    fileFocusMode: layout.preset === "file_focus",
  };
}

export function railWidthBounds(rail: WorkbenchRail): { minimum: number; maximum: number } {
  return rail === "left"
    ? { minimum: LEFT_RAIL_MIN_WIDTH, maximum: LEFT_RAIL_MAX_WIDTH }
    : { minimum: RIGHT_RAIL_MIN_WIDTH, maximum: RIGHT_RAIL_MAX_WIDTH };
}

export function clampRailWidth(rail: WorkbenchRail, width: number): number {
  const { minimum, maximum } = railWidthBounds(rail);
  if (!Number.isFinite(width)) return workbenchPanel(DEFAULT_WORKBENCH_LAYOUT, rail === "left" ? "navigation" : "inspector").size;
  return Math.min(maximum, Math.max(minimum, Math.round(width)));
}

export function resizeRailWidth(rail: WorkbenchRail, startingWidth: number, horizontalDelta: number): number {
  const nextWidth = rail === "left"
    ? startingWidth + horizontalDelta
    : startingWidth - horizontalDelta;
  return clampRailWidth(rail, nextWidth);
}

export function keyboardRailWidth(rail: WorkbenchRail, currentWidth: number, key: string): number | undefined {
  const { minimum, maximum } = railWidthBounds(rail);
  if (key === "Home") return minimum;
  if (key === "End") return maximum;
  if (key === "ArrowLeft") return clampRailWidth(rail, currentWidth + (rail === "left" ? -RAIL_KEYBOARD_STEP : RAIL_KEYBOARD_STEP));
  if (key === "ArrowRight") return clampRailWidth(rail, currentWidth + (rail === "left" ? RAIL_KEYBOARD_STEP : -RAIL_KEYBOARD_STEP));
  return undefined;
}

export function shouldAutoCollapseRightRail(viewportWidth: number): boolean {
  return viewportWidth < COMPACT_LAYOUT_BREAKPOINT;
}

export function fitRailWidths(
  viewportWidth: number,
  leftWidth: number,
  rightWidth: number,
  leftVisible: boolean,
  rightVisible: boolean,
): { leftWidth: number; rightWidth: number } {
  let left = clampRailWidth("left", leftWidth);
  let right = clampRailWidth("right", rightWidth);
  const available = Math.max(0, Math.floor(viewportWidth) - MIN_CONVERSATION_WIDTH - RAIL_SEPARATORS_WIDTH);
  let excess = (leftVisible ? left : 0) + (rightVisible ? right : 0) - available;
  if (excess > 0 && rightVisible) {
    const reduction = Math.min(excess, right - RIGHT_RAIL_MIN_WIDTH);
    right -= reduction;
    excess -= reduction;
  }
  if (excess > 0 && leftVisible) {
    left -= Math.min(excess, left - LEFT_RAIL_MIN_WIDTH);
  }
  return { leftWidth: left, rightWidth: right };
}

export function clampFileTreeWidth(width: number): number {
  if (!Number.isFinite(width)) return workbenchPanel(DEFAULT_WORKBENCH_LAYOUT, "file_tree").size;
  return Math.min(FILE_TREE_MAX_WIDTH, Math.max(FILE_TREE_MIN_WIDTH, Math.round(width)));
}

export function resizeFileTree(startingWidth: number, horizontalDelta: number): { collapsed: boolean; width: number } {
  const requested = startingWidth - horizontalDelta;
  return requested < FILE_TREE_COLLAPSE_THRESHOLD
    ? { collapsed: true, width: clampFileTreeWidth(startingWidth) }
    : { collapsed: false, width: clampFileTreeWidth(requested) };
}

export function clampTerminalHeight(height: number): number {
  if (!Number.isFinite(height)) return workbenchPanel(DEFAULT_WORKBENCH_LAYOUT, "terminal").size;
  return Math.min(TERMINAL_MAX_HEIGHT, Math.max(TERMINAL_MIN_HEIGHT, Math.round(height)));
}

export function resizeTerminal(startingHeight: number, verticalDelta: number): { collapsed: boolean; height: number } {
  const requested = startingHeight - verticalDelta;
  return requested < TERMINAL_COLLAPSE_THRESHOLD
    ? { collapsed: true, height: clampTerminalHeight(startingHeight) }
    : { collapsed: false, height: clampTerminalHeight(requested) };
}
