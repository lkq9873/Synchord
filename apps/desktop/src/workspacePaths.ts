/**
 * Workspace path rules, shared by whatever renders them.
 *
 * These four lived in `WorkspacePicker.tsx` alongside the shipped shell's
 * dropdown. The redesign replaced that dropdown with `WorkspaceSelector` and a later change removed the shipped shell, leaving a 227-line component
 * nothing rendered wrapped around the rules everything still needs. The rules
 * moved out; the component was deleted.
 */

import type { DurableProject } from "./generated/DurableProject";

const MAX_AGENT_PATH_BYTES = 4096;
const MAX_RECENT_PROJECTS = 8;

/** A folder's own name: the last part of a path as WSL or Windows writes it. */
export function workspaceDisplayName(path: string): string {
  const normalized = path.trim().replace(/[\\/]+$/, "");
  return normalized.split(/[\\/]/).filter(Boolean).at(-1) ?? "Workspace";
}

/** A project's own name where it has one, or its folder's. */
export function projectDisplayName(project: Pick<DurableProject, "name" | "workspacePath">): string {
  return project.name?.trim() || workspaceDisplayName(project.workspacePath);
}

/** The folders a project has besides the first, where its conversations start. */
export function projectExtraFolders(project: Pick<DurableProject, "folders" | "workspacePath">): string[] {
  return (project.folders ?? []).filter((path) => path !== project.workspacePath);
}

/**
 * An absolute folder on the Agents' side: as WSL (or Linux) writes it, or,
 * for the Windows service, a drive or network share path.
 */
export function validAgentWorkspacePath(path: string): boolean {
  const trimmed = path.trim();
  return (
    (trimmed.startsWith("/") || /^[A-Za-z]:\\/.test(trimmed) || /^\\\\[^\\]+\\[^\\]+/.test(trimmed)) &&
    !trimmed.includes("\0") &&
    new TextEncoder().encode(trimmed).byteLength <= MAX_AGENT_PATH_BYTES
  );
}

export function broadWorkspaceRoot(path: string): boolean {
  const trimmed = path.trim();
  // A drive, or the folder every Windows user's home is in.
  if (/^[A-Za-z]:\\?$/.test(trimmed) || /^[A-Za-z]:\\Users\\?$/i.test(trimmed)) return true;
  const normalized = trimmed.replace(/\/+$/, "") || "/";
  return (
    normalized === "/" ||
    normalized === "/mnt" ||
    normalized === "/home" ||
    /^\/mnt\/[a-z]$/i.test(normalized)
  );
}

/**
 * Folders the person took out of the recent list (the
 * list kept every folder ever used), by when: one opened again since comes
 * back. Only the list forgets; the project and its conversations stay.
 */
export type HiddenRecents = Readonly<Record<string, number>>;

const HIDDEN_RECENTS_KEY = "synchord.desktop.hidden-recent-workspaces.v1";
const MAX_HIDDEN_RECENTS = 64;

export function readHiddenRecents(storage: Pick<Storage, "getItem"> | undefined): HiddenRecents {
  try {
    const value = JSON.parse(storage?.getItem(HIDDEN_RECENTS_KEY) ?? "{}") as unknown;
    if (!value || typeof value !== "object" || Array.isArray(value)) return {};
    return Object.fromEntries(Object.entries(value).filter((entry): entry is [string, number] => validAgentWorkspacePath(entry[0]) && typeof entry[1] === "number" && Number.isFinite(entry[1])));
  } catch { return {}; }
}

/** `path` taken out of the list now; the oldest are dropped past the bound. */
export function hideRecent(hidden: HiddenRecents, path: string, now: number, storage?: Pick<Storage, "setItem">): HiddenRecents {
  const next = Object.fromEntries(Object.entries({ ...hidden, [path]: now }).sort((a, b) => b[1] - a[1]).slice(0, MAX_HIDDEN_RECENTS));
  try { storage?.setItem(HIDDEN_RECENTS_KEY, JSON.stringify(next)); } catch { /* kept for this window only */ }
  return next;
}

export function recentWorkspacePaths(projects: DurableProject[], hidden: HiddenRecents = {}): string[] {
  return [...projects]
    .filter((project) => (hidden[project.workspacePath] ?? -Infinity) < project.lastOpenedAtUnixMs)
    .sort((left, right) => right.lastOpenedAtUnixMs - left.lastOpenedAtUnixMs)
    .map((project) => project.workspacePath)
    .filter((path, index, paths) => paths.indexOf(path) === index)
    .slice(0, MAX_RECENT_PROJECTS);
}
