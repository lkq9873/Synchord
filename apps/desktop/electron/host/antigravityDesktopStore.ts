/**
 * Antigravity's desktop app (2.0) on Windows keeps its conversations under
 * the Windows user's `.gemini\antigravity` (its own `--app_data_dir`), apart from the Agents'
 * where they run in WSL. History lists them as Antigravity's desktop store:
 * a desktop store is the Windows one, always (they never run
 * the desktop app inside WSL). agentd reads the folder and never writes it;
 * the host names it, in the Agents' namespace, as it does Codex desktop's.
 */
import { existsSync } from "node:fs";
import { win32 } from "node:path";
import type { NativeHistoryLocation } from "../../src/generated/NativeHistoryLocation";
import { windowsWorkspaceToAgentPath } from "./workspacePath";

/** A store with conversations in it: its catalog or its conversations' folder. */
export function holdsAntigravityHistory(directory: string, exists: (path: string) => boolean = existsSync): boolean {
  return ["conversation_summaries.db", "conversations"].some((name) => exists(win32.join(directory, name)));
}

export function antigravityDesktopLocations(
  platform: NodeJS.Platform | string,
  home: string,
  distro: string | undefined,
  holdsHistory: (directory: string) => boolean = holdsAntigravityHistory,
): NativeHistoryLocation[] {
  if (platform !== "win32") return [];
  const directory = win32.join(home, ".gemini", "antigravity");
  const mapped = windowsWorkspaceToAgentPath(directory, distro);
  if (!mapped.ok || !mapped.path.startsWith("/mnt/") || !holdsHistory(directory)) return [];
  return [{ agent: "antigravity", sourceId: "desktop", directory: mapped.path }];
}
