/**
 * Codex's Windows desktop app keeps its conversations apart from the Codex
 * the Agents run in WSL: under the Windows user's `.codex`, or `CODEX_HOME`
 * when that names a Windows folder. History lists them as their own store
 * ("Codex desktop"); agentd reads that directory's
 * history files and never starts a writer on it. The host finds it and names
 * it, in the Agents' namespace, when it initializes the service: agentd does
 * not know a Windows user or a drive letter.
 */
import { existsSync } from "node:fs";
import { win32 } from "node:path";
import type { NativeHistoryLocation } from "../../src/generated/NativeHistoryLocation";
import type { AgentEnvironment } from "../../src/desktopHostContract";
import { windowsServiceWorkspacePath, windowsWorkspaceToAgentPath } from "./workspacePath";

/** A Codex store with conversations in it: its sessions, its archived ones, or its index. */
export function holdsCodexHistory(directory: string, exists: (path: string) => boolean = existsSync): boolean {
  return ["sessions", "archived_sessions", "state_5.sqlite"].some((name) => exists(win32.join(directory, name)));
}

export function codexDesktopLocations(
  platform: NodeJS.Platform | string,
  env: Readonly<Record<string, string | undefined>>,
  home: string,
  distro: string | undefined,
  holdsHistory: (directory: string) => boolean = holdsCodexHistory,
): NativeHistoryLocation[] {
  if (platform !== "win32") return [];
  const configured = env.CODEX_HOME?.trim();
  const directory = configured && win32.isAbsolute(configured) ? configured : win32.join(home, ".codex");
  const mapped = windowsWorkspaceToAgentPath(directory, distro);
  // A folder inside WSL would be the Agents' own Codex store, already listed
  // as Codex's CLI history: only a Windows drive's is the desktop app's.
  if (!mapped.ok || !mapped.path.startsWith("/mnt/") || !holdsHistory(directory)) return [];
  return [{ agent: "codex", sourceId: "desktop", directory: mapped.path }];
}

/**
 * Where a conversation of the desktop app worked, in the Agents' namespace:
 * its recorded folder, a Windows path or a `\\wsl.localhost` one, converted as
 * the folder picker converts. A copy continues there unless the person
 * chooses another folder.
 */
export function agentPathForForeignWorkspace(
  platform: NodeJS.Platform | string,
  recorded: string,
  distro: string | undefined,
  environment: AgentEnvironment = "wsl",
): { ok: true; path: string } | { ok: false; message: string } {
  if (platform !== "win32") return { ok: false, message: "Only a Windows desktop can map a Windows folder for the Agents." };
  // The Windows service works in Windows' own folders, as recorded; one WSL
  // names is the WSL service's.
  if (environment === "windows") {
    return recorded.startsWith("/")
      ? { ok: false, message: "This conversation worked in WSL. Run the Agents in WSL (Settings, Environment) to go on with it there." }
      : windowsServiceWorkspacePath(recorded);
  }
  // The desktop app running its Agent in WSL records the folder as WSL names
  // it (`/home/person/projects/Synchord`): already the Agents' own.
  // The service says so when the folder is not there.
  if (recorded.startsWith("/")) {
    const path = recorded.replace(/\/+$/, "") || "/";
    return path.includes("\0") || Buffer.byteLength(path, "utf8") > 4096
      ? { ok: false, message: "The recorded folder is too long or invalid." }
      : { ok: true, path };
  }
  return windowsWorkspaceToAgentPath(recorded, distro);
}
