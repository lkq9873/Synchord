import type { RelPath } from "./generated/RelPath";
import type { SessionId } from "./generated/SessionId";

interface RecentFileEntry {
  sessionId: SessionId;
  paths: RelPath[];
  updatedAt: number;
}

export interface RecentFileState {
  schemaVersion: 1;
  sessions: RecentFileEntry[];
}

interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

const STORAGE_KEY = "synchord.desktop.recent-files.v1";
const MAX_BYTES = 64 * 1024;
const MAX_SESSIONS = 64;
const MAX_PATHS = 12;
const MAX_PATH_BYTES = 4096;

const emptyState = (): RecentFileState => ({ schemaVersion: 1, sessions: [] });

function validRelativePath(value: unknown): value is RelPath {
  if (typeof value !== "string" || value.length === 0 || new TextEncoder().encode(value).byteLength > MAX_PATH_BYTES || value.startsWith("/")) return false;
  const parts = value.split("/");
  return parts.every((part) => part.length > 0 && part !== "." && part !== "..");
}

export function parse(raw: string): RecentFileState | undefined {
  if (new TextEncoder().encode(raw).byteLength > MAX_BYTES) return undefined;
  try {
    const value = JSON.parse(raw) as Record<string, unknown>;
    if (!value || typeof value !== "object" || Array.isArray(value) || Object.keys(value).some((key) => !["schemaVersion", "sessions"].includes(key))) return undefined;
    if (value.schemaVersion !== 1 || !Array.isArray(value.sessions) || value.sessions.length > MAX_SESSIONS) return undefined;
    const sessions: RecentFileEntry[] = [];
    for (const item of value.sessions) {
      if (!item || typeof item !== "object" || Array.isArray(item)) return undefined;
      const entry = item as Record<string, unknown>;
      if (Object.keys(entry).some((key) => !["sessionId", "paths", "updatedAt"].includes(key))) return undefined;
      if (typeof entry.sessionId !== "string" || entry.sessionId.length === 0 || entry.sessionId.length > 256) return undefined;
      if (!Array.isArray(entry.paths) || entry.paths.length > MAX_PATHS || !entry.paths.every(validRelativePath)) return undefined;
      if (typeof entry.updatedAt !== "number" || !Number.isSafeInteger(entry.updatedAt) || entry.updatedAt < 0) return undefined;
      sessions.push({ sessionId: entry.sessionId, paths: entry.paths, updatedAt: entry.updatedAt });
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

export function readRecentFiles(storage = browserStorage()): RecentFileState {
  if (!storage) return emptyState();
  try {
    const raw = storage.getItem(STORAGE_KEY);
    return raw ? parse(raw) ?? emptyState() : emptyState();
  } catch {
    return emptyState();
  }
}

export function recentPaths(state: RecentFileState, sessionId?: SessionId): RelPath[] {
  return sessionId ? state.sessions.find((entry) => entry.sessionId === sessionId)?.paths ?? [] : [];
}

export function recordRecentFile(
  state: RecentFileState,
  sessionId: SessionId,
  path: RelPath,
  updatedAt = Date.now(),
  storage = browserStorage(),
): RecentFileState {
  if (!validRelativePath(path)) return state;
  const existing = state.sessions.find((entry) => entry.sessionId === sessionId);
  const entry: RecentFileEntry = {
    sessionId,
    paths: [path, ...(existing?.paths ?? []).filter((current) => current !== path)].slice(0, MAX_PATHS),
    updatedAt,
  };
  const next: RecentFileState = {
    schemaVersion: 1,
    sessions: [entry, ...state.sessions.filter((current) => current.sessionId !== sessionId)]
      .sort((left, right) => right.updatedAt - left.updatedAt)
      .slice(0, MAX_SESSIONS),
  };
  const serialized = JSON.stringify(next);
  if (new TextEncoder().encode(serialized).byteLength > MAX_BYTES) return state;
  try {
    storage?.setItem(STORAGE_KEY, serialized);
  } catch {
    // Recent-file UX is best-effort in restricted WebViews.
  }
  return next;
}

function persist(state: RecentFileState, storage = browserStorage()): RecentFileState {
  const serialized = JSON.stringify(state);
  if (new TextEncoder().encode(serialized).byteLength > MAX_BYTES) return state;
  try {
    storage?.setItem(STORAGE_KEY, serialized);
  } catch {
    // Recent-file UX is best-effort in restricted WebViews.
  }
  return state;
}

export function removeRecentFile(
  state: RecentFileState,
  sessionId: SessionId,
  path: RelPath,
  storage = browserStorage(),
): RecentFileState {
  const entry = state.sessions.find((current) => current.sessionId === sessionId);
  if (!entry || !entry.paths.includes(path)) return state;
  const paths = entry.paths.filter((current) => current !== path);
  const sessions = paths.length === 0
    ? state.sessions.filter((current) => current.sessionId !== sessionId)
    : state.sessions.map((current) => current.sessionId === sessionId ? { ...current, paths } : current);
  return persist({ schemaVersion: 1, sessions }, storage);
}

export function clearRecentFiles(
  state: RecentFileState,
  sessionId: SessionId,
  storage = browserStorage(),
): RecentFileState {
  if (!state.sessions.some((entry) => entry.sessionId === sessionId)) return state;
  return persist({ schemaVersion: 1, sessions: state.sessions.filter((entry) => entry.sessionId !== sessionId) }, storage);
}
