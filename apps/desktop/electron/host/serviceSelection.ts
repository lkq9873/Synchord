import { execFile } from "node:child_process";
import { open } from "node:fs/promises";
import { resolve } from "node:path";

import { BUNDLED_AGENTD_PATH } from "../../src/serviceSelection";
import { connectFailure, encodeConnectFailure, validAgentdPath, type ConnectFailure } from "./wslText";

/** Probe and connect resolve exactly the same setting; neither falls back to PATH. */
export async function resolveAgentdPath(
  platform: string,
  distro: string | undefined,
  requested: string,
  embedded: { available: boolean; path?: string },
): Promise<string> {
  if (requested.trim() !== BUNDLED_AGENTD_PATH) return requested.trim();
  if (!embedded.available || !embedded.path || !["linux", "win32"].includes(platform)) {
    throw new Error(encodeConnectFailure(connectFailure("noEmbeddedAgentd")));
  }
  const path = resolve(embedded.path);
  // An incomplete package must fail here, not run an unrelated installed service.
  const file = await open(path, "r");
  try {
    const header = Buffer.alloc(4);
    const { bytesRead } = await file.read(header, 0, 4, 0);
    if (bytesRead !== 4 || !header.equals(Buffer.from([0x7f, 0x45, 0x4c, 0x46]))) {
      throw new Error(encodeConnectFailure(connectFailure("noEmbeddedAgentd", "The bundled service is not a Linux executable.")));
    }
  } finally {
    await file.close();
  }
  if (platform !== "win32") return path;
  return await wslPathOf(distro, path);
}

/**
 * The Windows service this build carries, as an
 * absolute Windows path. Nothing else stands in for it: not an `agentd.exe`
 * on `PATH`, and not the Linux service.
 */
export async function resolveWindowsService(platform: string, embedded: { available: boolean; path?: string }): Promise<string> {
  if (platform !== "win32" || !embedded.available || !embedded.path) {
    throw new Error(encodeConnectFailure(connectFailure("windowsServiceMissing")));
  }
  const path = resolve(embedded.path);
  let header: Buffer;
  try {
    const file = await open(path, "r");
    try {
      header = Buffer.alloc(2);
      const { bytesRead } = await file.read(header, 0, 2, 0);
      if (bytesRead !== 2) header = Buffer.alloc(0);
    } finally {
      await file.close();
    }
  } catch (error) {
    throw new Error(encodeConnectFailure(connectFailure("windowsServiceMissing", (error as Error).message)));
  }
  // A Windows executable begins `MZ`; anything else is not the service.
  if (!header.equals(Buffer.from("MZ", "latin1"))) {
    throw new Error(encodeConnectFailure(connectFailure("windowsServiceMissing", "The carried Windows service is not a Windows executable.")));
  }
  return path;
}

/**
 * A failed start of the Windows service, said as one: the bridge's reasons
 * speak of WSL and `wsl.exe`, which have no part in it. The evidence (the
 * service's own words, the exit) is kept as the detail.
 */
export function windowsServiceFailure(error: unknown): Error {
  const message = error instanceof Error ? error.message : String(error);
  let failure: Partial<ConnectFailure> | undefined;
  try {
    failure = JSON.parse(message) as Partial<ConnectFailure>;
  } catch {
    failure = undefined;
  }
  if (failure?.reason === "windowsServiceMissing" || failure?.reason === "alreadyConnected") return error instanceof Error ? error : new Error(message);
  const detail = [failure?.detail, failure ? undefined : message].filter(Boolean).join("\n");
  return new Error(encodeConnectFailure(connectFailure("windowsServiceFailed", detail || undefined)));
}

/**
 * The bundled service's path inside WSL, asked once per distro. Every
 * `wsl.exe` costs a round trip, and a cold one waits for WSL to boot; the
 * host asks at launch (`prewarmBundledAgentd`) so the answer is ready when
 * the workbench connects. A failure is not kept.
 */
const wslPaths = new Map<string, Promise<string>>();

function wslPathOf(distro: string | undefined, path: string): Promise<string> {
  const key = `${distro ?? ""}\u0000${path}`;
  const known = wslPaths.get(key);
  if (known) return known;
  const args = distro ? ["--distribution", distro] : [];
  args.push("--exec", "wslpath", "-a", "-u", path);
  const pending = new Promise<string>((accept, reject) => {
    execFile("wsl.exe", args, { encoding: "utf8", windowsHide: true, timeout: 8_000, maxBuffer: 8192 }, (error, stdout, stderr) => {
      if (error) return reject(new Error(encodeConnectFailure(connectFailure("spawnFailed", stderr || error.message))));
      const converted = stdout.trim();
      if (!converted.startsWith("/") || !validAgentdPath(converted) || /[\r\n]/.test(converted)) {
        return reject(new Error("WSL did not resolve the bundled service to an absolute Agent path."));
      }
      accept(converted);
    });
  });
  wslPaths.set(key, pending);
  pending.catch(() => wslPaths.delete(key));
  return pending;
}

/**
 * Start WSL while the window loads. Opening Synchord used to boot WSL only
 * once the workbench had rendered and asked to connect; this overlaps the
 * boot with the window, and the path it resolves is the one the connection
 * asks for with the default distro. Errors are left to that connection.
 */
export function prewarmBundledAgentd(platform: string, embedded: { available: boolean; path?: string }): void {
  if (platform !== "win32" || !embedded.available || !embedded.path) return;
  void resolveAgentdPath(platform, undefined, BUNDLED_AGENTD_PATH, embedded).catch(() => undefined);
}
