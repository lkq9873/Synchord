import type { RelPath } from "./generated/RelPath";
import type { SessionId } from "./generated/SessionId";

export type StoredPreviewKind = "file" | "image" | "diff";

export interface StoredPreviewTab {
  kind: StoredPreviewKind;
  path: RelPath;
  /** A diff's repository, in a project of several; absent for the only or the primary one. */
  repository?: string;
  line?: number;
  column?: number;
}

interface StoredPreviewSession {
  sessionId: SessionId;
  tabs: StoredPreviewTab[];
  activeId?: string;
  visible: boolean;
  updatedAt: number;
}

export interface PreviewGroupState {
  schemaVersion: 1;
  sessions: StoredPreviewSession[];
}

interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

const STORAGE_KEY = "synchord.desktop.preview-groups.v1";
const MAX_BYTES = 64 * 1024;
const MAX_SESSIONS = 64;
const MAX_TABS = 12;
const MAX_PATH_BYTES = 4096;
const MAX_LOCATION = 10_000_000;

const emptyState = (): PreviewGroupState => ({ schemaVersion: 1, sessions: [] });

export function previewTabId(tab: Pick<StoredPreviewTab, "kind" | "path" | "repository">): string {
  return tab.repository ? `${tab.kind}:${tab.repository}::${tab.path}` : `${tab.kind}:${tab.path}`;
}

function validRelativePath(value: unknown): value is RelPath {
  if (typeof value !== "string" || value.length === 0 || new TextEncoder().encode(value).byteLength > MAX_PATH_BYTES || value.startsWith("/")) return false;
  return value.split("/").every((part) => part.length > 0 && part !== "." && part !== "..");
}

function validLocation(value: unknown): value is number | undefined {
  return value === undefined || (typeof value === "number" && Number.isSafeInteger(value) && value >= 1 && value <= MAX_LOCATION);
}

function parseTab(value: unknown): StoredPreviewTab | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const tab = value as Record<string, unknown>;
  if (Object.keys(tab).some((key) => !["kind", "path", "line", "column", "repository"].includes(key))) return undefined;
  if (tab.kind !== "file" && tab.kind !== "image" && tab.kind !== "diff") return undefined;
  if (!validRelativePath(tab.path) || !validLocation(tab.line) || !validLocation(tab.column)) return undefined;
  if (tab.column !== undefined && tab.line === undefined) return undefined;
  if (tab.repository !== undefined && (tab.kind !== "diff" || typeof tab.repository !== "string" || !tab.repository.startsWith("/")
    || new TextEncoder().encode(tab.repository).byteLength > MAX_PATH_BYTES)) return undefined;
  return { kind: tab.kind, path: tab.path, line: tab.line, column: tab.column, ...(tab.repository ? { repository: tab.repository as string } : {}) };
}

export function parse(raw: string): PreviewGroupState | undefined {
  if (new TextEncoder().encode(raw).byteLength > MAX_BYTES) return undefined;
  try {
    const value = JSON.parse(raw) as Record<string, unknown>;
    if (!value || typeof value !== "object" || Array.isArray(value) || Object.keys(value).some((key) => !["schemaVersion", "sessions"].includes(key))) return undefined;
    if (value.schemaVersion !== 1 || !Array.isArray(value.sessions) || value.sessions.length > MAX_SESSIONS) return undefined;
    const sessions: StoredPreviewSession[] = [];
    for (const item of value.sessions) {
      if (!item || typeof item !== "object" || Array.isArray(item)) return undefined;
      const entry = item as Record<string, unknown>;
      if (Object.keys(entry).some((key) => !["sessionId", "tabs", "activeId", "visible", "updatedAt"].includes(key))) return undefined;
      if (typeof entry.sessionId !== "string" || entry.sessionId.length === 0 || entry.sessionId.length > 256) return undefined;
      if (!Array.isArray(entry.tabs) || entry.tabs.length > MAX_TABS) return undefined;
      const tabs = entry.tabs.map(parseTab);
      if (tabs.some((tab) => !tab)) return undefined;
      const concreteTabs = tabs as StoredPreviewTab[];
      const ids = concreteTabs.map(previewTabId);
      if (new Set(ids).size !== ids.length) return undefined;
      if (entry.activeId !== undefined && (typeof entry.activeId !== "string" || !ids.includes(entry.activeId))) return undefined;
      if (typeof entry.visible !== "boolean") return undefined;
      if (typeof entry.updatedAt !== "number" || !Number.isSafeInteger(entry.updatedAt) || entry.updatedAt < 0) return undefined;
      sessions.push({ sessionId: entry.sessionId, tabs: concreteTabs, activeId: entry.activeId, visible: entry.visible, updatedAt: entry.updatedAt });
    }
    return { schemaVersion: 1, sessions };
  } catch {
    return undefined;
  }
}

function browserStorage(): StorageLike | undefined {
  try {
    return globalThis.localStorage;
  } catch {
    return undefined;
  }
}

export function readPreviewGroups(storage = browserStorage()): PreviewGroupState {
  if (!storage) return emptyState();
  try {
    const raw = storage.getItem(STORAGE_KEY);
    return raw ? parse(raw) ?? emptyState() : emptyState();
  } catch {
    return emptyState();
  }
}

export function previewGroup(state: PreviewGroupState, sessionId: SessionId): Omit<StoredPreviewSession, "sessionId" | "updatedAt"> {
  const entry = state.sessions.find((session) => session.sessionId === sessionId);
  return entry ? { tabs: entry.tabs, activeId: entry.activeId, visible: entry.visible } : { tabs: [], visible: false };
}

export function recordPreviewGroup(
  state: PreviewGroupState,
  sessionId: SessionId,
  tabs: StoredPreviewTab[],
  activeId: string | undefined,
  visible: boolean,
  updatedAt = Date.now(),
  storage = browserStorage(),
): PreviewGroupState {
  const boundedTabs = tabs.slice(0, MAX_TABS);
  if (boundedTabs.some((tab) => !parseTab(tab))) return state;
  const ids = boundedTabs.map(previewTabId);
  if (new Set(ids).size !== ids.length || (activeId !== undefined && !ids.includes(activeId))) return state;
  const sessions = boundedTabs.length === 0
    ? state.sessions.filter((entry) => entry.sessionId !== sessionId)
    : [{ sessionId, tabs: boundedTabs, activeId, visible, updatedAt }, ...state.sessions.filter((entry) => entry.sessionId !== sessionId)]
      .sort((left, right) => right.updatedAt - left.updatedAt)
      .slice(0, MAX_SESSIONS);
  const next: PreviewGroupState = { schemaVersion: 1, sessions };
  const serialized = JSON.stringify(next);
  if (new TextEncoder().encode(serialized).byteLength > MAX_BYTES) return state;
  try {
    storage?.setItem(STORAGE_KEY, serialized);
  } catch {
    // Preview navigation remains usable when WebView storage is unavailable.
  }
  return next;
}
