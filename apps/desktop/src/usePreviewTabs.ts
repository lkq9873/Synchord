import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { GitFileChange } from "./generated/GitFileChange";
import type { InspectWorkspacePathsParams } from "./generated/InspectWorkspacePathsParams";
import type { InspectWorkspacePathsResponse } from "./generated/InspectWorkspacePathsResponse";
import type { PreviewWorkspaceFileParams } from "./generated/PreviewWorkspaceFileParams";
import type { PreviewWorkspaceFileResponse } from "./generated/PreviewWorkspaceFileResponse";
import type { ReadGitDiffParams } from "./generated/ReadGitDiffParams";
import type { ReadGitDiffResponse } from "./generated/ReadGitDiffResponse";
import type { ReadWorkspaceFileParams } from "./generated/ReadWorkspaceFileParams";
import type { ReadWorkspaceFileResponse } from "./generated/ReadWorkspaceFileResponse";
import type { ReadWorkspaceImageParams } from "./generated/ReadWorkspaceImageParams";
import type { ReadWorkspaceImageResponse } from "./generated/ReadWorkspaceImageResponse";
import type { RelPath } from "./generated/RelPath";
import { previewGroup, previewTabId, readPreviewGroups, recordPreviewGroup, type StoredPreviewTab } from "./previewGroups";
import { applyPreviewObservation, type PreviewStaleReason } from "./previewObservation";
import { callAgentd } from "./rpc";
import { reorderById } from "./previewTabOrder";
import type { WorkspaceReference } from "./workspaceReferences";
import { workspacePreviewKind } from "./workspacePreview";

export interface PreviewTab {
  id: string;
  kind: "file" | "image" | "diff";
  path: RelPath;
  /** A diff's repository, in a project of several. */
  repository?: string;
  loading: boolean;
  file?: ReadWorkspaceFileResponse;
  image?: ReadWorkspaceImageResponse;
  /** A PDF or Office file, read by `workspace.previewFile`; the tab stays a "file" one when kept. */
  document?: PreviewWorkspaceFileResponse;
  /** The worksheet a workbook's tab shows; its first when absent. */
  sheet?: string;
  diff?: ReadGitDiffResponse;
  error?: string;
  revision?: string;
  staleReason?: PreviewStaleReason;
  line?: number;
  column?: number;
  offsetBytes?: number;
  startLine?: number;
}

interface PreviewTabsOptions {
  connected: boolean;
  sessionId?: string;
  visible: boolean;
  onError: (cause: unknown) => void;
  onOpen: () => void;
  onEmpty: () => void;
  onRecordRecent: (sessionId: string, path: RelPath) => void;
}

export function usePreviewTabs(options: PreviewTabsOptions) {
  const [groupState, setGroupState] = useState(() => readPreviewGroups());
  const [tabs, setTabs] = useState<PreviewTab[]>([]);
  const [activeId, setActiveId] = useState<string>();
  const preparedSessionIdRef = useRef<string | undefined>(undefined);
  const callbacksRef = useRef(options);
  const observationInFlightRef = useRef(new Set<string>());
  // The latest read of each tab: an older one that answers later is not shown.
  const readsRef = useRef({ next: 0, latest: new Map<string, number>() });
  callbacksRef.current = options;

  const readRevision = useCallback(async (sessionId: string, path: RelPath): Promise<string | undefined> => {
    const params: InspectWorkspacePathsParams = { sessionId, paths: [path] };
    const response = await callAgentd<InspectWorkspacePathsResponse>("workspace.inspectPaths", params);
    const state = response.paths[0];
    return state?.status === "file" ? state.revision : undefined;
  }, []);

  const load = useCallback(async (sessionId: string, tab: Pick<PreviewTab, "id" | "kind" | "path" | "offsetBytes" | "startLine" | "repository" | "sheet">): Promise<boolean> => {
    // A tab's id is its kind and path, which another conversation's tab can
    // share: an answer counts only while the tabs are still this
    // conversation's and no newer read of the tab has begun.
    const reads = readsRef.current;
    const read = ++reads.next;
    reads.latest.set(tab.id, read);
    const stillCurrent = () => (preparedSessionIdRef.current ?? callbacksRef.current.sessionId) === sessionId && reads.latest.get(tab.id) === read;
    const show = (change: (tabs: PreviewTab[]) => PreviewTab[]) => {
      if (stillCurrent()) setTabs(change);
    };
    show((current) => current.map((item) => item.id === tab.id
      ? { ...item, loading: true, error: undefined }
      : item));
    try {
      if (tab.kind === "image") {
        const params: ReadWorkspaceImageParams = { sessionId, path: tab.path };
        const image = await callAgentd<ReadWorkspaceImageResponse>("workspace.readImage", params);
        const revision = await readRevision(sessionId, tab.path).catch(() => undefined);
        show((current) => current.map((item) => item.id === tab.id
          ? { ...item, image, file: undefined, diff: undefined, revision, staleReason: undefined, loading: false }
          : item));
      } else if (tab.kind === "file" && workspacePreviewKind(tab.path) === "document") {
        const params: PreviewWorkspaceFileParams = { sessionId, path: tab.path, ...(tab.sheet ? { sheet: tab.sheet } : {}) };
        const document = await callAgentd<PreviewWorkspaceFileResponse>("workspace.previewFile", params);
        show((current) => current.map((item) => item.id === tab.id
          ? { ...item, document, file: undefined, image: undefined, diff: undefined, revision: document.revision, staleReason: undefined, loading: false }
          : item));
      } else if (tab.kind === "file") {
        const params: ReadWorkspaceFileParams = {
          sessionId,
          path: tab.path,
          offsetBytes: tab.offsetBytes,
          startLine: tab.startLine,
        };
        const file = await callAgentd<ReadWorkspaceFileResponse>("workspace.readFile", params);
        const revision = await readRevision(sessionId, tab.path).catch(() => undefined);
        show((current) => current.map((item) => item.id === tab.id
          ? { ...item, file, image: undefined, diff: undefined, revision, staleReason: undefined, loading: false }
          : item));
      } else {
        const params: ReadGitDiffParams = { sessionId, path: tab.path, ...(tab.repository ? { repository: tab.repository } : {}) };
        const diff = await callAgentd<ReadGitDiffResponse>("git.readDiff", params);
        show((current) => current.map((item) => item.id === tab.id
          ? { ...item, diff, file: undefined, image: undefined, revision: undefined, staleReason: undefined, loading: false }
          : item));
      }
      return stillCurrent();
    } catch (cause) {
      if (!stillCurrent()) return false;
      callbacksRef.current.onError(cause);
      const message = cause instanceof Error ? cause.message : String(cause);
      show((current) => current.map((item) => item.id === tab.id
        ? { ...item, error: message, loading: false }
        : item));
      return false;
    }
  }, [readRevision]);

  const reset = useCallback(() => {
    preparedSessionIdRef.current = undefined;
    setTabs([]);
    setActiveId(undefined);
  }, []);

  const start = useCallback((sessionId: string) => {
    preparedSessionIdRef.current = sessionId;
    setTabs([]);
    setActiveId(undefined);
  }, []);

  const restore = useCallback((sessionId: string) => {
    preparedSessionIdRef.current = sessionId;
    const restored = previewGroup(groupState, sessionId);
    const restoredTabs: PreviewTab[] = restored.tabs.map((tab) => ({
      ...tab,
      id: previewTabId(tab),
      loading: false,
    }));
    const restoredActiveId = restored.activeId ?? restoredTabs[0]?.id;
    setTabs(restoredTabs);
    setActiveId(restoredActiveId);
    if (restored.visible && restoredActiveId) callbacksRef.current.onOpen();
    const restoredActiveTab = restoredTabs.find((tab) => tab.id === restoredActiveId);
    if (restored.visible && restoredActiveTab) void load(sessionId, restoredActiveTab);
    return { visible: restored.visible, activeId: restoredActiveId };
  }, [groupState, load]);

  const openFile = useCallback(async (path: RelPath, location?: Pick<WorkspaceReference, "line" | "column">) => {
    const sessionId = callbacksRef.current.sessionId;
    if (!sessionId) return;
    const kind = workspacePreviewKind(path) === "image" ? "image" : "file";
    const id = previewTabId({ kind, path });
    callbacksRef.current.onOpen();
    setActiveId(id);
    const startLine = location?.line !== undefined ? Math.max(1, location.line - 40) : undefined;
    const existing = tabs.find((tab) => tab.id === id);
    const alreadyCurrent = Boolean(existing && (existing.file || existing.image || existing.document) && !existing.staleReason && existing.startLine === startLine);
    setTabs((current) => current.some((tab) => tab.id === id)
      ? current.map((tab) => tab.id === id ? { ...tab, kind, line: location?.line, column: location?.column, startLine, offsetBytes: undefined, error: undefined } : tab)
      : [...current, { id, kind, path, line: location?.line, column: location?.column, startLine, loading: false }]);
    if (alreadyCurrent) return;
    if (await load(sessionId, { id, kind, path, startLine })) callbacksRef.current.onRecordRecent(sessionId, path);
  }, [load, tabs]);

  /** A change's diff; `repository` names which, in a project of several. */
  const openDiff = useCallback(async (change: GitFileChange, repository?: string) => {
    const sessionId = callbacksRef.current.sessionId;
    if (!sessionId) return;
    const id = previewTabId({ kind: "diff", path: change.path, repository });
    callbacksRef.current.onOpen();
    setActiveId(id);
    const existing = tabs.find((tab) => tab.id === id);
    if (existing?.diff && !existing.staleReason) return;
    setTabs((current) => current.some((tab) => tab.id === id)
      ? current.map((tab) => tab.id === id ? { ...tab, error: undefined } : tab)
      : [...current, { id, kind: "diff", path: change.path, repository, loading: false }]);
    await load(sessionId, { id, kind: "diff", path: change.path, repository });
  }, [load, tabs]);

  const select = useCallback((tab: PreviewTab) => {
    setActiveId(tab.id);
    callbacksRef.current.onOpen();
    const sessionId = callbacksRef.current.sessionId;
    if (sessionId && ((!tab.file && !tab.image && !tab.document && !tab.diff) || tab.staleReason)) void load(sessionId, tab);
  }, [load]);

  const reload = useCallback(() => {
    const sessionId = callbacksRef.current.sessionId;
    const active = tabs.find((tab) => tab.id === activeId);
    if (sessionId && active) void load(sessionId, active);
  }, [activeId, load, tabs]);

  const loadWindow = useCallback((offsetBytes: number) => {
    const sessionId = callbacksRef.current.sessionId;
    const active = tabs.find((tab) => tab.id === activeId);
    if (!sessionId || !active || active.kind !== "file") return;
    const next = { ...active, offsetBytes, startLine: undefined, staleReason: undefined };
    setTabs((current) => current.map((tab) => tab.id === active.id ? next : tab));
    void load(sessionId, next);
  }, [activeId, load, tabs]);

  /** Another worksheet of the workbook in view. */
  const selectSheet = useCallback((sheet: string) => {
    const sessionId = callbacksRef.current.sessionId;
    const active = tabs.find((tab) => tab.id === activeId);
    if (!sessionId || !active?.document) return;
    const next = { ...active, sheet, staleReason: undefined };
    setTabs((current) => current.map((tab) => tab.id === active.id ? next : tab));
    void load(sessionId, next);
  }, [activeId, load, tabs]);

  const close = useCallback((id: string) => {
    const index = tabs.findIndex((tab) => tab.id === id);
    if (index < 0) return;
    const remaining = tabs.filter((tab) => tab.id !== id);
    setTabs(remaining);
    if (activeId === id) {
      const replacement = remaining[Math.min(index, remaining.length - 1)];
      setActiveId(replacement?.id);
      if (!replacement) callbacksRef.current.onEmpty();
    }
  }, [activeId, tabs]);

  const reorder = useCallback((sourceId: string, targetId: string) => {
    setTabs((current) => reorderById(current, sourceId, targetId));
  }, []);

  const markDiffsStale = useCallback(() => {
    setTabs((current) => current.map((tab) => tab.kind === "diff" && tab.diff
      ? { ...tab, staleReason: "workspace_changed" }
      : tab));
  }, []);

  useEffect(() => {
    const sessionId = options.sessionId;
    if (!sessionId || preparedSessionIdRef.current !== sessionId) return;
    const storedTabs: StoredPreviewTab[] = tabs.map((tab) => ({
      kind: tab.kind,
      path: tab.path,
      line: tab.line,
      column: tab.column,
      ...(tab.repository ? { repository: tab.repository } : {}),
    }));
    setGroupState((current) => recordPreviewGroup(current, sessionId, storedTabs, activeId, options.visible && Boolean(activeId)));
  }, [activeId, options.sessionId, options.visible, tabs]);

  useEffect(() => {
    const sessionId = options.sessionId;
    if (!options.connected || !sessionId) return;
    let disposed = false;
    const observe = async () => {
      if (observationInFlightRef.current.has(sessionId)) return;
      const paths = [...new Set(tabs
        .filter((tab) => tab.kind !== "diff" && (tab.file || tab.image || tab.document) && !tab.loading)
        .map((tab) => tab.path))];
      if (paths.length === 0) return;
      observationInFlightRef.current.add(sessionId);
      try {
        const params: InspectWorkspacePathsParams = { sessionId, paths };
        const response = await callAgentd<InspectWorkspacePathsResponse>("workspace.inspectPaths", params);
        if (!disposed && callbacksRef.current.sessionId === sessionId) {
          setTabs((current) => applyPreviewObservation(current, response.paths));
        }
      } catch {
        // Connection/session failures are surfaced by their owner; a failed poll does not mark stale.
      } finally {
        observationInFlightRef.current.delete(sessionId);
      }
    };
    void observe();
    const interval = globalThis.setInterval(() => void observe(), 2_500);
    return () => {
      disposed = true;
      globalThis.clearInterval(interval);
    };
  }, [options.connected, options.sessionId, tabs]);

  const activeTab = useMemo(() => tabs.find((tab) => tab.id === activeId), [activeId, tabs]);

  return { tabs, activeId, activeTab, reset, start, restore, openFile, openDiff, select, reload, loadWindow, selectSheet, close, reorder, markDiffsStale };
}
