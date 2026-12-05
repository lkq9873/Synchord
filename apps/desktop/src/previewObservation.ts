import type { RelPath } from "./generated/RelPath";
import type { WorkspacePathState } from "./generated/WorkspacePathState";

export type PreviewStaleReason = "changed" | "missing" | "unavailable" | "workspace_changed";

export interface ObservablePreviewTab {
  kind: "file" | "image" | "diff";
  path: RelPath;
  revision?: string;
  staleReason?: PreviewStaleReason;
}

export function applyPreviewObservation<T extends ObservablePreviewTab>(tabs: T[], states: WorkspacePathState[]): T[] {
  const byPath = new Map(states.map((state) => [state.path, state]));
  let changed = false;
  const next = tabs.map((tab) => {
    if (tab.kind === "diff" || tab.staleReason) return tab;
    const state = byPath.get(tab.path);
    if (!state) return tab;
    let observed: T = tab;
    if (state.status === "missing") observed = { ...tab, staleReason: "missing" };
    else if (state.status !== "file" || !state.revision) observed = { ...tab, staleReason: "unavailable" };
    else if (!tab.revision) observed = { ...tab, revision: state.revision };
    else if (state.revision !== tab.revision) observed = { ...tab, staleReason: "changed" };
    if (observed !== tab) changed = true;
    return observed;
  });
  return changed ? next : tabs;
}

export function previewStaleMessage(reason: PreviewStaleReason): string {
  switch (reason) {
    case "changed": return "This file changed on disk after it was loaded. Reload to view the current contents.";
    case "missing": return "This file was removed or renamed after it was loaded. The previous preview remains visible until you close or reload it.";
    case "unavailable": return "Synchord can no longer inspect this path safely. The previous preview remains visible.";
    case "workspace_changed": return "The working tree changed after this Diff was loaded. Reload to compare the current state.";
  }
}
