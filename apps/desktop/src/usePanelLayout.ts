import { useCallback, useMemo, useState } from "react";

import {
  cloneWorkbenchLayout,
  legacyWorkbenchLayoutView,
  updateWorkbenchPanel,
  type WorkbenchLayout,
  type WorkbenchPanelId,
} from "./workbenchLayout";

type ValueUpdate<T> = T | ((current: T) => T);

function resolve<T>(current: T, update: ValueUpdate<T>): T {
  return typeof update === "function" ? (update as (current: T) => T)(current) : update;
}

export function usePanelLayout(initial: WorkbenchLayout) {
  const [layout, setLayout] = useState(() => cloneWorkbenchLayout(initial));

  const setPanelSize = useCallback((id: WorkbenchPanelId, update: ValueUpdate<number>) => {
    setLayout((current) => {
      const view = legacyWorkbenchLayoutView(current);
      const currentSize = id === "navigation" ? view.leftWidth
        : id === "inspector" ? view.rightWidth
          : id === "file_tree" ? view.fileTreeWidth
            : id === "terminal" ? view.terminalHeight : 0;
      return updateWorkbenchPanel(current, id, { size: resolve(currentSize, update) });
    });
  }, []);

  const setPanelCollapsed = useCallback((id: WorkbenchPanelId, update: ValueUpdate<boolean>) => {
    setLayout((current) => {
      const panel = current.panels.find((candidate) => candidate.id === id);
      if (!panel) return current;
      return updateWorkbenchPanel(current, id, { collapsed: resolve(panel.collapsed, update) });
    });
  }, []);

  const setFileFocusMode = useCallback((update: ValueUpdate<boolean>) => {
    setLayout((current) => ({ ...current, preset: resolve(current.preset === "file_focus", update) ? "file_focus" : "default" }));
  }, []);

  const reset = useCallback((next: WorkbenchLayout) => setLayout(cloneWorkbenchLayout(next)), []);
  const view = useMemo(() => legacyWorkbenchLayoutView(layout), [layout]);

  return {
    layout,
    reset,
    leftRailWidth: view.leftWidth,
    setLeftRailWidth: (update: ValueUpdate<number>) => setPanelSize("navigation", update),
    rightRailWidth: view.rightWidth,
    setRightRailWidth: (update: ValueUpdate<number>) => setPanelSize("inspector", update),
    fileTreeWidth: view.fileTreeWidth,
    setFileTreeWidth: (update: ValueUpdate<number>) => setPanelSize("file_tree", update),
    terminalHeight: view.terminalHeight,
    setTerminalHeight: (update: ValueUpdate<number>) => setPanelSize("terminal", update),
    leftRailCollapsed: view.leftCollapsed,
    setLeftRailCollapsed: (update: ValueUpdate<boolean>) => setPanelCollapsed("navigation", update),
    rightRailCollapsed: view.rightCollapsed,
    setRightRailCollapsed: (update: ValueUpdate<boolean>) => setPanelCollapsed("inspector", update),
    fileTreeCollapsed: view.fileTreeCollapsed,
    setFileTreeCollapsed: (update: ValueUpdate<boolean>) => setPanelCollapsed("file_tree", update),
    recentFilesCollapsed: view.recentFilesCollapsed,
    setRecentFilesCollapsed: (update: ValueUpdate<boolean>) => setPanelCollapsed("recent_files", update),
    terminalCollapsed: view.terminalCollapsed,
    setTerminalCollapsed: (update: ValueUpdate<boolean>) => setPanelCollapsed("terminal", update),
    fileFocusMode: view.fileFocusMode,
    setFileFocusMode,
  };
}
