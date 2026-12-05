import type { AgentEnvironment } from "./desktopHostContract";

/** agentd's code for a folder of no project: it is added as one only when the person says so. */
export const DIRECTORY_NOT_A_PROJECT = -32055;

/**
 * The folder typed after `/cd`, as the conversation's own side writes it.
 * `session.changeDirectory` takes the service's own paths, or one relative to
 * the conversation's folder, and does not translate between the two sides:
 * the Windows service reads `/work/app` as `\work\app` on its own drive, and a
 * bare `C:` as its process's own folder on that drive (review round 9). So a
 * Windows folder given to a WSL conversation goes to the host to be named as
 * WSL names it (`windows`), `/mnt/c/…` given to a Windows conversation is its
 * drive path, and what would land on another folder of the same name is
 * refused here.
 */
export type TypedDirectory =
  | { kind: "as-is"; path: string }
  | { kind: "windows"; path: string }
  | { kind: "refused"; reason: "linuxOnWindows" | "driveRelative" };

export function typedDirectory(typed: string, side: AgentEnvironment | undefined): TypedDirectory | undefined {
  let path = typed.trim();
  // Quoted, as a shell takes a folder with spaces in its name.
  const quoted = /^(["'])([\s\S]*)\1$/.exec(path);
  if (quoted) path = quoted[2].trim();
  if (!path) return undefined;
  const drive = /^[A-Za-z]:/.test(path);
  const windowsWritten = drive || path.startsWith("\\\\");
  if (side === "windows") {
    if (drive && !/^[A-Za-z]:[\\/]/.test(path)) return { kind: "refused", reason: "driveRelative" };
    if (path.startsWith("/")) {
      const mounted = /^\/mnt\/([A-Za-z])(?:\/+([\s\S]*))?$/.exec(path);
      if (!mounted) return { kind: "refused", reason: "linuxOnWindows" };
      return { kind: "as-is", path: `${mounted[1].toUpperCase()}:\\${(mounted[2] ?? "").replaceAll("/", "\\")}` };
    }
    return { kind: "as-is", path };
  }
  if (side === "wsl" && windowsWritten) return { kind: "windows", path };
  return { kind: "as-is", path };
}
