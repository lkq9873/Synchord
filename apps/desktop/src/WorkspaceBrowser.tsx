import { useCallback, useEffect, useRef, useState } from "react";

import type { ListWorkspaceDirectoryParams } from "./generated/ListWorkspaceDirectoryParams";
import type { ListWorkspaceDirectoryResponse } from "./generated/ListWorkspaceDirectoryResponse";
import type { RelPath } from "./generated/RelPath";
import { useUiText } from "./locale";
import type { SearchWorkspaceFilesParams } from "./generated/SearchWorkspaceFilesParams";
import type { SearchWorkspaceFilesResponse } from "./generated/SearchWorkspaceFilesResponse";
import type { SessionId } from "./generated/SessionId";
import type { WorkspaceEntry } from "./generated/WorkspaceEntry";
import { callAgentd } from "./rpc";

interface DirectoryState {
  entries: WorkspaceEntry[];
  expanded: boolean;
  loading: boolean;
  error?: string;
}

interface WorkspaceBrowserProps {
  onClearRecent: () => void;
  onError: (error: unknown) => void;
  onOpenFile: (path: RelPath) => void;
  onRemoveRecent: (path: RelPath) => void;
  onToggleRecent: () => void;
  recentCollapsed: boolean;
  selectedPath?: RelPath;
  recentPaths?: RelPath[];
  sessionId: SessionId;
}

function TreeIcon({ kind }: { kind: WorkspaceEntry["kind"] }) {
  if (kind === "directory") {
    return (
      <svg aria-hidden="true" className="tree-entry-icon" viewBox="0 0 24 24">
        <path d="M3.5 6.5h6l2 2h9v9.5h-17Z" />
      </svg>
    );
  }
  if (kind === "symlink") {
    return (
      <svg aria-hidden="true" className="tree-entry-icon" viewBox="0 0 24 24">
        <path d="M8 7H5.5a3.5 3.5 0 0 0 0 7H9m6 0h3.5a3.5 3.5 0 0 0 0-7H15m-7 3.5h8" />
      </svg>
    );
  }
  return (
    <svg aria-hidden="true" className="tree-entry-icon" viewBox="0 0 24 24">
      <path d="M6 3.5h8l4 4V20H6Zm8 0v4h4" />
    </svg>
  );
}

export function WorkspaceBrowser({
  onClearRecent,
  onError,
  onOpenFile,
  onRemoveRecent,
  onToggleRecent,
  recentCollapsed,
  recentPaths = [],
  selectedPath,
  sessionId,
}: WorkspaceBrowserProps) {
  const uiText = useUiText();
  const refreshInFlight = useRef(new Set<string>());
  const sessionIdRef = useRef(sessionId);
  sessionIdRef.current = sessionId;
  const [directories, setDirectories] = useState<
    Record<string, DirectoryState>
  >({});
  const [searchQuery, setSearchQuery] = useState("");
  const [search, setSearch] = useState<{
    loading: boolean;
    paths: RelPath[];
    truncated: boolean;
    error?: string;
  }>({ loading: false, paths: [], truncated: false });

  const loadDirectory = useCallback(
    async (directory?: RelPath) => {
      const key = directory ?? "";
      setDirectories((current) => ({
        ...current,
        [key]: {
          entries: current[key]?.entries ?? [],
          expanded: true,
          loading: true,
        },
      }));
      try {
        const params: ListWorkspaceDirectoryParams = { sessionId, directory };
        const response = await callAgentd<ListWorkspaceDirectoryResponse>(
          "workspace.listDirectory",
          params,
        );
        if (sessionIdRef.current !== sessionId) return;
        setDirectories((current) => ({
          ...current,
          [key]: { entries: response.entries, expanded: true, loading: false },
        }));
      } catch (cause) {
        if (sessionIdRef.current !== sessionId) return;
        const message = cause instanceof Error ? cause.message : String(cause);
        setDirectories((current) => ({
          ...current,
          [key]: {
            entries: current[key]?.entries ?? [],
            expanded: true,
            loading: false,
            error: message,
          },
        }));
        onError(cause);
      }
    },
    [onError, sessionId],
  );

  const refreshExpandedDirectories = useCallback(async () => {
    if (refreshInFlight.current.has(sessionId)) return;
    refreshInFlight.current.add(sessionId);
    const keys = Object.entries(directories)
      .filter(([, state]) => state.expanded)
      .map(([key]) => key);
    try {
      await Promise.all(keys.map(async (key) => {
        const directory = key === "" ? undefined : key;
        try {
          const params: ListWorkspaceDirectoryParams = { sessionId, directory };
          const response = await callAgentd<ListWorkspaceDirectoryResponse>(
            "workspace.listDirectory",
            params,
          );
          if (sessionIdRef.current !== sessionId) return;
          setDirectories((current) => {
            const previous = current[key];
            if (!previous) return current;
            const same = previous.entries.length === response.entries.length
              && previous.entries.every((entry, index) => {
                const next = response.entries[index];
                return next
                  && entry.path === next.path
                  && entry.kind === next.kind
                  && entry.byteLen === next.byteLen;
              });
            if (same) return current;
            return { ...current, [key]: { ...previous, entries: response.entries, error: undefined } };
          });
        } catch {
          // Connection/session failures are surfaced by their owner; a failed poll does not blank the tree.
        }
      }));
    } finally {
      refreshInFlight.current.delete(sessionId);
    }
  }, [directories, sessionId]);

  useEffect(() => {
    setDirectories({});
    void loadDirectory();
  }, [loadDirectory]);

  useEffect(() => {
    const interval = globalThis.setInterval(() => void refreshExpandedDirectories(), 2_500);
    return () => globalThis.clearInterval(interval);
  }, [refreshExpandedDirectories]);

  useEffect(() => {
    const query = searchQuery.trim();
    if (!query) {
      setSearch({ loading: false, paths: [], truncated: false });
      return;
    }
    let stale = false;
    setSearch((current) => ({ ...current, loading: true, error: undefined }));
    const timer = globalThis.setTimeout(() => {
      const params: SearchWorkspaceFilesParams = { sessionId, query };
      void callAgentd<SearchWorkspaceFilesResponse>(
        "workspace.searchFiles",
        params,
      )
        .then((response) => {
          if (!stale)
            setSearch({
              loading: false,
              paths: response.paths,
              truncated: response.truncated,
            });
        })
        .catch((cause) => {
          if (stale) return;
          const message =
            cause instanceof Error ? cause.message : String(cause);
          setSearch({
            loading: false,
            paths: [],
            truncated: false,
            error: message,
          });
          onError(cause);
        });
    }, 180);
    return () => {
      stale = true;
      globalThis.clearTimeout(timer);
    };
  }, [onError, searchQuery, sessionId]);

  function toggleDirectory(path: RelPath) {
    const current = directories[path];
    if (!current) {
      void loadDirectory(path);
      return;
    }
    setDirectories((all) => ({
      ...all,
      [path]: { ...current, expanded: !current.expanded },
    }));
  }

  function renderEntries(directory?: RelPath, depth = 0) {
    const state = directories[directory ?? ""];
    if (!state) return null;
    return (
      <>
        {state.entries.map((entry) => {
          const child = directories[entry.path];
          const expandable = entry.kind === "directory";
          const selected = entry.kind === "file" && entry.path === selectedPath;
          return (
            <div key={entry.path}>
              <button
                className={`tree-entry ${selected ? "selected" : ""}`}
                disabled={!expandable && entry.kind !== "file"}
                onClick={() =>
                  expandable
                    ? toggleDirectory(entry.path)
                    : onOpenFile(entry.path)
                }
                style={{ paddingLeft: `${7 + depth * 13}px` }}
                title={entry.path}
                type="button"
              >
                <span
                  className={`tree-chevron ${expandable ? "visible" : ""} ${child?.expanded ? "expanded" : ""}`}
                >
                  ›
                </span>
                <TreeIcon kind={entry.kind} />
                <span>{entry.name}</span>
              </button>
              {expandable &&
                child?.expanded &&
                renderEntries(entry.path, depth + 1)}
              {expandable && child?.loading && (
                <div
                  className="tree-note"
                  style={{ paddingLeft: `${32 + depth * 13}px` }}
                >
                  {uiText.workspaceBrowser.loading}
                </div>
              )}
              {expandable && child?.error && (
                <div
                  className="tree-note error"
                  style={{ paddingLeft: `${32 + depth * 13}px` }}
                >
                  {uiText.workspaceBrowser.cannotOpenFolder}
                </div>
              )}
            </div>
          );
        })}
      </>
    );
  }

  const root = directories[""];
  return (
    <div className="workspace-tree">
      <div className="workspace-file-search">
        <input
          aria-label={uiText.workspaceBrowser.searchLabel}
          maxLength={128}
          onChange={(event) => setSearchQuery(event.target.value)}
          placeholder={uiText.workspaceBrowser.searchPlaceholder}
          type="search"
          value={searchQuery}
        />
      </div>
      {searchQuery.trim() ? (
        <div className="workspace-search-results">
          {search.loading && (
            <div className="tree-root-note">
              {uiText.workspaceBrowser.searching}
            </div>
          )}
          {search.error && (
            <div className="tree-root-note error">
              {uiText.workspaceBrowser.searchUnavailable}
            </div>
          )}
          {!search.loading && !search.error && search.paths.length === 0 && (
            <div className="tree-root-note">
              {uiText.workspaceBrowser.noMatches}
            </div>
          )}
          {!search.loading &&
            search.paths.map((path) => (
              <button
                className={`tree-entry search-result ${path === selectedPath ? "selected" : ""}`}
                key={path}
                onClick={() => onOpenFile(path)}
                title={path}
                type="button"
              >
                <TreeIcon kind="file" />
                <span>{path}</span>
              </button>
            ))}
          {search.truncated && (
            <div className="tree-root-note">
              {uiText.workspaceBrowser.truncated}
            </div>
          )}
        </div>
      ) : (
        <>
          {recentPaths.length > 0 && (
            <div className="workspace-recent-files">
              <div className="workspace-recent-heading">
                <button
                  aria-expanded={!recentCollapsed}
                  className="workspace-recent-toggle"
                  onClick={onToggleRecent}
                  type="button"
                >
                  <span
                    className={`tree-chevron visible ${recentCollapsed ? "" : "expanded"}`}
                  >
                    ›
                  </span>
                  <strong>{uiText.workspaceBrowser.recent}</strong>
                </button>
                <button
                  className="workspace-recent-clear"
                  onClick={onClearRecent}
                  type="button"
                >
                  {uiText.workspaceBrowser.clear}
                </button>
              </div>
              {!recentCollapsed &&
                recentPaths.slice(0, 6).map((path) => (
                  <div className="workspace-recent-row" key={path}>
                    <button
                      className={`tree-entry search-result ${path === selectedPath ? "selected" : ""}`}
                      onClick={() => onOpenFile(path)}
                      title={path}
                      type="button"
                    >
                      <TreeIcon kind="file" />
                      <span>{path}</span>
                    </button>
                    <button
                      aria-label={uiText.workspaceBrowser.removeRecent(path)}
                      className="workspace-recent-remove"
                      onClick={() => onRemoveRecent(path)}
                      title={uiText.workspaceBrowser.removeRecentTitle}
                      type="button"
                    >
                      ×
                    </button>
                  </div>
                ))}
            </div>
          )}
          {root?.loading && (
            <div className="tree-root-note">
              {uiText.workspaceBrowser.loadingWorkspace}
            </div>
          )}
          {root?.error && (
            <div className="tree-root-note error">
              {uiText.workspaceBrowser.workspaceUnavailable}
            </div>
          )}
          {root && !root.loading && root.entries.length === 0 && (
            <div className="tree-root-note">
              {uiText.workspaceBrowser.workspaceEmpty}
            </div>
          )}
          {renderEntries()}
        </>
      )}
    </div>
  );
}
