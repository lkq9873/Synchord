import type { WslDistro, WslHostStatus } from "./wslHost";

/**
 * What a Windows computer still needs before Synchord can reach its Agents,
 * one step at a time, in the order it is needed (a new
 * computer without WSL was told to install it and left there; and where
 * several distributions are installed, which one should be a choice).
 */
export type SetupStep =
  /** No `wsl.exe` at all: a Windows that has no WSL to turn on. */
  | { kind: "no_wsl_program" }
  /** `wsl.exe` is there and WSL is not turned on. */
  | { kind: "install_wsl" }
  /** WSL without a distribution a person could work in. */
  | { kind: "install_distribution" }
  /** Several to choose from on a first start, or the chosen one is gone. */
  | { kind: "choose_distribution"; distros: WslDistro[]; missing?: string };

/** Docker Desktop keeps its engine in distributions of its own; they are not a person's Linux. */
function usable(distro: WslDistro): boolean {
  return !/^docker-desktop/i.test(distro.name);
}

/**
 * WSL with a distribution a person could work in: where a new Windows
 * desktop asks whether its Agents run there or on Windows itself.
 */
export function wslUsable(status: WslHostStatus | undefined): boolean {
  return status?.hostKind === "wsl" && status.presence === "available" && status.distros.some(usable);
}

/**
 * The step in front of the person, or none when there is nothing to ask.
 *
 * A computer that has connected before is not asked which distribution: it
 * goes on with the one it has used (the default where none was chosen), and
 * Settings, Environment changes it. `firstStart` is a desktop that has kept no
 * settings yet.
 */
export function setupStep(status: WslHostStatus | undefined, chosen: string, firstStart: boolean): SetupStep | undefined {
  if (!status || status.hostKind !== "wsl") return undefined;
  if (status.presence === "missingWsl") return { kind: "no_wsl_program" };
  if (status.presence === "notInstalled") return { kind: "install_wsl" };
  if (status.presence === "noDistros") return { kind: "install_distribution" };
  if (status.presence !== "available") return undefined;
  const distros = status.distros.filter(usable);
  if (distros.length === 0) return { kind: "install_distribution" };
  const saved = chosen.trim();
  if (saved && !status.selectedDistroFound) return { kind: "choose_distribution", distros, missing: saved };
  if (!saved && firstStart && distros.length > 1) return { kind: "choose_distribution", distros };
  return undefined;
}
