/**
 * Claude's desktop app on Windows writes its Claude Code sessions where the
 * Windows Claude Code CLI does, the Windows user's `.claude`, apart from the Agents' where they run in WSL. History lists them as
 * Claude Code's desktop store: a desktop store is the Windows one, always. agentd reads `projects` there and never writes
 * it; the host names the folder, in the
 * Agents' namespace, as it does Codex desktop's and Antigravity desktop's.
 * Where the Agents run on Windows the store is Claude Code's own and is not
 * named twice.
 */
import { existsSync, readdirSync } from "node:fs";
import { win32 } from "node:path";
import type { NativeHistoryLocation } from "../../src/generated/NativeHistoryLocation";
import { windowsWorkspaceToAgentPath } from "./workspacePath";

/** A store with sessions in it: its projects folder. Nothing else in it is read. */
export function holdsClaudeHistory(directory: string, exists: (path: string) => boolean = existsSync): boolean {
  return exists(win32.join(directory, "projects"));
}

export function claudeDesktopLocations(
  platform: NodeJS.Platform | string,
  home: string,
  distro: string | undefined,
  holdsHistory: (directory: string) => boolean = holdsClaudeHistory,
): NativeHistoryLocation[] {
  if (platform !== "win32") return [];
  const directory = win32.join(home, ".claude");
  const mapped = windowsWorkspaceToAgentPath(directory, distro);
  if (!mapped.ok || !mapped.path.startsWith("/mnt/") || !holdsHistory(directory)) return [];
  return [{ agent: "claude", sourceId: "desktop", directory: mapped.path }];
}

/**
 * Where Claude's desktop app lists its Claude Code conversations
 * (`claude-code-sessions`): its Store edition under `%LOCALAPPDATA%\Claude-Data\<package>`,
 * the other under `%APPDATA%\Claude`. Deleting a conversation in the app takes
 * it off that list and leaves its transcript, which History then hides. Only the folder is found here; agentd reads the list.
 */
export function claudeDesktopListFolder(
  env: Partial<Record<"LOCALAPPDATA" | "APPDATA", string>>,
  home: string,
  exists: (path: string) => boolean = existsSync,
  names: (directory: string) => string[] = (directory) => { try { return readdirSync(directory); } catch { return []; } },
): string | undefined {
  const local = env.LOCALAPPDATA || win32.join(home, "AppData", "Local");
  const roaming = env.APPDATA || win32.join(home, "AppData", "Roaming");
  const data = win32.join(local, "Claude-Data");
  return [...names(data).map((name) => win32.join(data, name, "claude-code-sessions")), win32.join(roaming, "Claude", "claude-code-sessions")]
    .find((path) => exists(path));
}

/**
 * The desktop app's list for a service: in WSL by its `/mnt` path, on Windows as it is.
 * `distro` is the WSL service's; none for the Windows service.
 */
export function claudeDesktopListLocations(
  platform: NodeJS.Platform | string,
  folder: string | undefined,
  service: { windows: true } | { distro: string | undefined },
): NativeHistoryLocation[] {
  if (platform !== "win32" || !folder) return [];
  if ("windows" in service) return [{ agent: "claude", sourceId: "desktop-list", directory: folder }];
  const mapped = windowsWorkspaceToAgentPath(folder, service.distro);
  return mapped.ok && mapped.path.startsWith("/mnt/") ? [{ agent: "claude", sourceId: "desktop-list", directory: mapped.path }] : [];
}
