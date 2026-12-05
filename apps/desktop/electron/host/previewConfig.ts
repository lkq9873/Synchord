/**
 * Which Synchord this process is.
 *
 * A preview must not seed itself into the installed application's data, share
 * its taskbar identity or reuse its state directory. The Tauri previews solved
 * this with a separate bundle identifier per build; here the same thing is one
 * small file plus two environment variables, so a preview can be built without
 * a second packaging configuration.
 *
 * `id` becomes the Windows application-user-model id and the state directory
 * name, so two Synchords with different ids cannot see each other's settings,
 * local storage or `IndexedDB`.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";

export interface PreviewIdentity {
  id: string;
  name: string;
  userDataDir: string | undefined;
  /** Shown in the workbench title bar so a preview is never mistaken for the install. */
  titleSuffix: string | undefined;
}

export const DEFAULT_IDENTITY: PreviewIdentity = {
  id: "dev.synchord.desktop",
  name: "Synchord",
  userDataDir: undefined,
  titleSuffix: undefined,
};

function readIdentityFile(path: string): Partial<PreviewIdentity> | undefined {
  try {
    const parsed: unknown = JSON.parse(readFileSync(path, "utf8"));
    if (typeof parsed !== "object" || parsed === null) return undefined;
    return parsed as Partial<PreviewIdentity>;
  } catch {
    return undefined;
  }
}

function bounded(value: unknown, maximum: number): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  if (!trimmed || trimmed.length > maximum || trimmed.includes("\0")) return undefined;
  return trimmed;
}

/** Identity names a directory, so it may not contain a path separator. */
function boundedId(value: unknown): string | undefined {
  const trimmed = bounded(value, 128);
  return trimmed && /^[A-Za-z0-9._-]+$/.test(trimmed) ? trimmed : undefined;
}

/**
 * An acceptance run: a preview an agent starts to look at the real interface
 * without anyone's screen, never the installed application. Its window is placed off every screen and out of
 * the taskbar, its companion is off every screen too, it places no tray icon,
 * and a debugging port on this machine alone is how it is driven and
 * photographed.
 */
export interface AcceptanceRun {
  port: number;
  /** The home, on the Agent machine, its service and scripts start in: its own. */
  home: string;
  /**
   * The Windows home its Windows service starts in, when the run has one:
   * without it, a run that asks for Windows has no service to connect to.
   */
  windowsHome?: string;
}

/**
 * Only a preview with its own identity, its own data directory and its own
 * home on the Agent machine can be an acceptance run: the installed
 * application never opens a debugging port or hides itself, whatever its
 * environment says, and a preview that would share the person's home is not
 * one either.
 */
export function resolveAcceptance(identity: PreviewIdentity, env: NodeJS.ProcessEnv): AcceptanceRun | undefined {
  if (env.SYNCHORD_ACCEPTANCE !== "1" || identity.id === DEFAULT_IDENTITY.id || !identity.userDataDir) return undefined;
  const port = Number(env.SYNCHORD_ACCEPTANCE_PORT);
  const home = bounded(env.SYNCHORD_ACCEPTANCE_HOME, 4096);
  if (!Number.isInteger(port) || port < 1024 || port > 65535 || !home?.startsWith("/") || /[\r\n]/.test(home)) return undefined;
  const windowsHome = bounded(env.SYNCHORD_ACCEPTANCE_WINDOWS_HOME, 4096);
  const usableWindowsHome = windowsHome && /^[A-Za-z]:\\./.test(windowsHome) && !/[\r\n]/.test(windowsHome) ? windowsHome : undefined;
  return { port, home, ...(usableWindowsHome ? { windowsHome: usableWindowsHome } : {}) };
}

export function resolveIdentity(resourcesDir: string, env: NodeJS.ProcessEnv): PreviewIdentity {
  const file = readIdentityFile(join(resourcesDir, "synchord-preview.json")) ?? {};
  const id = boundedId(env.SYNCHORD_PREVIEW_ID) ?? boundedId(file.id) ?? DEFAULT_IDENTITY.id;
  const name = bounded(env.SYNCHORD_PREVIEW_NAME, 64) ?? bounded(file.name, 64) ?? DEFAULT_IDENTITY.name;
  const userDataDir = bounded(env.SYNCHORD_USER_DATA_DIR, 4096) ?? bounded(file.userDataDir, 4096);
  const titleSuffix = bounded(env.SYNCHORD_PREVIEW_TITLE, 64) ?? bounded(file.titleSuffix, 64);
  return { id, name, userDataDir, titleSuffix };
}
