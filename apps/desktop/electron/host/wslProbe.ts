/**
 * "Is there an Agent machine, and is `agentd` on it?" -- asked before any
 * session exists.
 *
 * Two hosts, one answer shape. On Windows this means listing WSL distributions
 * and running a probe script inside one; on a native host the WSL half falls
 * away entirely -- there is no distribution to choose, no bridge to cross and
 * no path namespace to translate -- and what is left is the half that was never
 * about WSL: is `agentd` where the setting says, what version is it, and does
 * this build carry one to install.
 *
 * The parsing lives in `wslText.ts` and is tested there. This file is the
 * process calls and the assembly.
 */
import { spawn } from "node:child_process";
import { chmod, mkdir, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import type { AgentEnvironment } from "../../src/desktopHostContract";
import { BUNDLED_AGENTD_PATH } from "../../src/serviceSelection";
import { resolveAgentdPath, resolveWindowsService } from "./serviceSelection";

import {
  AGENTD_INSTALL_SCRIPT,
  AGENTD_PROBE_SCRIPT,
  wslScriptPlan,
} from "./agentdCommand";
import {
  classifyPresence,
  classifyWslText,
  connectFailure,
  decodeWslOutput,
  embeddedAgentdFor,
  encodeConnectFailure,
  normalizeDistro,
  parseAgentdVersion,
  parseWslList,
  validAgentdPath,
  wslListResultIsConclusive,
  type AgentdProbe,
  type WslDistro,
  type WslHostStatus,
} from "./wslText";

export interface ProbeRequest {
  distro?: string;
  agentdPath: string;
}

/** Where the packaged Linux service sits, and what it is. */
export interface EmbeddedService {
  path: string | undefined;
  available: boolean;
  desktopVersion: string;
}

interface Captured {
  stdout: Uint8Array;
  stderr: Uint8Array;
  code: number | null;
  spawnNotFound: boolean;
  spawnError: string | undefined;
  timedOut: boolean;
}

function runCaptured(
  program: string,
  args: string[],
  limitMs: number,
  stdin?: Uint8Array,
): Promise<Captured> {
  return new Promise((resolve) => {
    const stdout: Buffer[] = [];
    const stderr: Buffer[] = [];
    let settled = false;
    const child = spawn(program, args, {
      stdio: [stdin ? "pipe" : "ignore", "pipe", "pipe"],
      windowsHide: true,
    });
    const finish = (captured: Omit<Captured, "stdout" | "stderr">) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve({ ...captured, stdout: Buffer.concat(stdout), stderr: Buffer.concat(stderr) });
    };
    const timer = setTimeout(() => {
      child.kill();
      finish({ code: null, spawnNotFound: false, spawnError: undefined, timedOut: true });
    }, limitMs);
    timer.unref?.();
    child.stdout?.on("data", (chunk: Buffer) => stdout.push(chunk));
    child.stderr?.on("data", (chunk: Buffer) => stderr.push(chunk));
    child.on("error", (error: NodeJS.ErrnoException) => {
      finish({
        code: null,
        spawnNotFound: error.code === "ENOENT",
        spawnError: error.message,
        timedOut: false,
      });
    });
    child.on("close", (code) => {
      finish({ code, spawnNotFound: false, spawnError: undefined, timedOut: false });
    });
    if (stdin && child.stdin) {
      child.stdin.on("error", () => undefined);
      child.stdin.end(stdin);
    }
  });
}

const UNPROBED: AgentdProbe = { status: "unprobed" };

function probeOf(status: AgentdProbe["status"]): AgentdProbe {
  return { status };
}

async function listDistros(): Promise<Captured> {
  const utf8 = await runCaptured("wsl.exe", ["--utf8", "--list", "--verbose"], 8_000);
  if (utf8.spawnNotFound || utf8.timedOut) return utf8;
  const stdout = decodeWslOutput(utf8.stdout);
  const stderr = decodeWslOutput(utf8.stderr);
  // Older builds do not know `--utf8` and answer with a usage error rather than
  // a list, so a second attempt without it is not redundant.
  if (wslListResultIsConclusive(stdout, stderr)) return utf8;
  return await runCaptured("wsl.exe", ["--list", "--verbose"], 8_000);
}

const wslHomes = new Map<string, string>();

/**
 * The WSL user's home in `distro` as Windows reaches it
 * (`\\wsl.localhost\<distro>\home\…`), so that the Windows service counts
 * WSL's usage records too (both sides counted
 * wherever the Agents run). Asked once a distro; nothing where WSL cannot say.
 */
export async function wslHomeForWindows(distro: string): Promise<string | undefined> {
  const named = normalizeDistro(distro, "win32");
  if (!named.ok || !named.distro) return undefined;
  const name = named.distro;
  const known = wslHomes.get(name);
  if (known) return known;
  const asked = await runCaptured("wsl.exe", ["-d", name, "--exec", "/bin/sh", "-c", 'printf %s "$HOME"'], 15_000);
  if (asked.timedOut || asked.spawnError || asked.code !== 0) return undefined;
  const home = Buffer.from(asked.stdout).toString("utf8").trim();
  if (home.length > 1024 || !/^\/[^\0\r\n\\]*$/.test(home)) return undefined;
  const path = `\\\\wsl.localhost\\${name}${home.replaceAll("/", "\\")}`;
  wslHomes.set(name, path);
  return path;
}

/** WSL's default distro now, as `wsl.exe --list` marks it. */
export async function defaultWslDistro(): Promise<string | undefined> {
  const list = await listDistros();
  if (list.timedOut || list.spawnError) return undefined;
  const distros = parseWslList(decodeWslOutput(list.stdout));
  return distros.find((distro) => distro.default)?.name ?? distros[0]?.name;
}

function hostStatusFromList(
  list: Captured,
  selected: string | undefined,
  embedded: EmbeddedService,
): { status: WslHostStatus; resolved: string | undefined } {
  const base = (presence: WslHostStatus["presence"], detail?: string): WslHostStatus => ({
    hostKind: "wsl",
    presence,
    distros: [],
    selectedDistro: selected,
    selectedDistroFound: false,
    agentd: UNPROBED,
    embedded: embeddedAgentdFor(embedded.desktopVersion, undefined, embedded.available),
    detail,
  });
  if (list.timedOut) {
    return { status: base("probeFailed", "Listing WSL distributions timed out."), resolved: undefined };
  }
  if (list.spawnError) {
    return {
      status: base(list.spawnNotFound ? "missingWsl" : "probeFailed", list.spawnError.slice(0, 512)),
      resolved: undefined,
    };
  }
  const stdout = decodeWslOutput(list.stdout);
  const stderr = decodeWslOutput(list.stderr);
  const combined = `${stdout}\n${stderr}`;
  const distros: WslDistro[] = parseWslList(stdout);
  const presence = classifyPresence(list.spawnNotFound, combined, distros);
  const defaultDistro = distros.find((distro) => distro.default)?.name ?? distros[0]?.name;
  const selectedDistro = selected ?? defaultDistro;
  const selectedDistroFound = Boolean(
    selectedDistro && distros.some((distro) => distro.name.toLowerCase() === selectedDistro.toLowerCase()),
  );
  const reason = presence === "available" ? undefined : classifyWslText(combined);
  return {
    status: {
      hostKind: "wsl",
      presence,
      distros,
      defaultDistro,
      selectedDistro,
      selectedDistroFound,
      agentd: UNPROBED,
      embedded: embeddedAgentdFor(embedded.desktopVersion, undefined, embedded.available),
      detail: reason ? connectFailure(reason).message : undefined,
    },
    resolved: selectedDistro,
  };
}

async function probeAgentdInWsl(distro: string | undefined, agentdPath: string): Promise<AgentdProbe> {
  if (!validAgentdPath(agentdPath)) return probeOf("unexpectedOutput");
  const plan = wslScriptPlan(distro, AGENTD_PROBE_SCRIPT, [agentdPath.trim()]);
  const captured = await runCaptured(plan.program, plan.args, 8_000);
  if (captured.timedOut) return probeOf("timedOut");
  if (captured.spawnError) return probeOf("unexpectedOutput");
  const stdout = decodeWslOutput(captured.stdout);
  const stderr = decodeWslOutput(captured.stderr);
  const reason = classifyWslText(`${stdout}\n${stderr}`);
  if (reason) {
    switch (reason) {
      case "agentdMissing":
        return probeOf("missing");
      case "agentdNotExecutable":
        return probeOf("notExecutable");
      case "initializeTimeout":
        return probeOf("timedOut");
      default:
        return probeOf("unexpectedOutput");
    }
  }
  if (stdout.includes("SYNCHORD_PROBE missing")) return probeOf("missing");
  const parsed = parseAgentdVersion(stdout);
  if (parsed) {
    return {
      status: "found",
      path: parsed.path || undefined,
      version: parsed.version,
      protocolVersion: parsed.protocolVersion,
    };
  }
  if (captured.code === 0 || stdout.includes("SYNCHORD_PROBE path ")) {
    const path = stdout
      .split("\n")
      .map((line) => line.trim())
      .find((line) => line.startsWith("SYNCHORD_PROBE path "))
      ?.slice("SYNCHORD_PROBE path ".length);
    return { status: "found", path: path && validAgentdPath(path) ? path : undefined };
  }
  return probeOf("unexpectedOutput");
}

async function probeAgentdNatively(agentdPath: string, embedded: EmbeddedService): Promise<WslHostStatus> {
  const finish = (agentd: AgentdProbe, detail?: string): WslHostStatus => ({
    hostKind: "native",
    // There is no host to be absent: this process is running on it.
    presence: "available",
    distros: [],
    selectedDistroFound: true,
    agentd,
    embedded: embeddedAgentdFor(embedded.desktopVersion, agentd.version, embedded.available),
    detail,
  });
  if (!validAgentdPath(agentdPath)) return finish(probeOf("missing"), "invalid agentd path");
  // Through the same login-shell prologue the connection uses, so the probe
  // answers for the environment `agentd` will actually start in.
  const captured = await runCaptured(
    "/bin/sh",
    ["-c", AGENTD_PROBE_SCRIPT, "synchord", agentdPath],
    20_000,
  );
  if (captured.timedOut) return finish(probeOf("timedOut"), "agentd --version timed out");
  if (captured.spawnError) return finish(probeOf("missing"), captured.spawnError);
  const stdout = Buffer.from(captured.stdout).toString("utf8");
  if (captured.code !== 0) return finish(probeOf("missing"), Buffer.from(captured.stderr).toString("utf8"));
  const parsed = parseAgentdVersion(stdout.split("\n").filter((line) => !line.startsWith("SYNCHORD_PROBE")).join("\n"));
  if (!parsed) return finish(probeOf("unexpectedOutput"), stdout);
  return finish({
    status: "found",
    path: stdout.match(/^SYNCHORD_PROBE path (.+)$/m)?.[1] ?? agentdPath,
    version: parsed.version,
    protocolVersion: parsed.protocolVersion,
  });
}

/**
 * The Windows service, asked its version directly:
 * no `wsl.exe`, no shell, and no distribution to list.
 */
async function probeWindowsService(service: EmbeddedService): Promise<WslHostStatus> {
  const finish = (agentd: AgentdProbe, detail?: string): WslHostStatus => ({
    serviceSource: "bundled",
    hostKind: "windows",
    presence: "available",
    distros: [],
    selectedDistroFound: true,
    agentd,
    embedded: embeddedAgentdFor(service.desktopVersion, agentd.version, service.available),
    detail,
  });
  let path: string;
  try {
    path = await resolveWindowsService(process.platform, service);
  } catch (error) {
    return finish(probeOf("missing"), (error as Error).message);
  }
  const captured = await runCaptured(path, ["--version"], 20_000);
  if (captured.timedOut) return finish(probeOf("timedOut"), "agentd --version timed out");
  if (captured.spawnError) return finish(probeOf("missing"), captured.spawnError);
  const stdout = Buffer.from(captured.stdout).toString("utf8");
  if (captured.code !== 0) return finish(probeOf("missing"), Buffer.from(captured.stderr).toString("utf8"));
  const parsed = parseAgentdVersion(stdout);
  if (!parsed) return finish(probeOf("unexpectedOutput"), stdout);
  return finish({ status: "found", path, version: parsed.version, protocolVersion: parsed.protocolVersion });
}

/** `windows`: the environment is Windows itself, and this is its service. */
export async function probeHost(request: ProbeRequest, embedded: EmbeddedService, windows?: { environment: AgentEnvironment; service: EmbeddedService }): Promise<WslHostStatus> {
  if (process.platform === "win32" && windows?.environment === "windows") return await probeWindowsService(windows.service);
  const serviceSource = request.agentdPath.trim() === BUNDLED_AGENTD_PATH ? "bundled" : "custom";
  if (process.platform !== "win32") {
    try {
      const path = await resolveAgentdPath(process.platform, undefined, request.agentdPath, embedded);
      return { ...await probeAgentdNatively(path, embedded), serviceSource };
    } catch (error) {
      return { hostKind: "native", presence: "available", distros: [], selectedDistroFound: true,
        agentd: { status: "missing" }, serviceSource,
        embedded: embeddedAgentdFor(embedded.desktopVersion, undefined, embedded.available), detail: (error as Error).message };
    }
  }
  const normalized = normalizeDistro(request.distro, process.platform);
  if (!normalized.ok) {
    return {
      hostKind: "wsl",
      presence: "probeFailed",
      distros: [],
      selectedDistro: request.distro,
      selectedDistroFound: false,
      agentd: UNPROBED,
      embedded: embeddedAgentdFor(embedded.desktopVersion, undefined, embedded.available),
      detail: connectFailure(normalized.reason).message,
    };
  }
  const list = await listDistros();
  const { status, resolved } = hostStatusFromList(list, normalized.distro, embedded);
  status.serviceSource = serviceSource;
  if (status.presence !== "available") return status;
  if (resolved !== undefined && !status.selectedDistroFound) {
    status.agentd = UNPROBED;
    status.detail = connectFailure("distroMissing").message;
    return status;
  }
  try {
    const path = await resolveAgentdPath(process.platform, resolved, request.agentdPath, embedded);
    status.agentd = await probeAgentdInWsl(resolved, path);
  } catch (error) {
    status.agentd = { status: "missing" };
    status.detail = (error as Error).message;
  }
  status.embedded = embeddedAgentdFor(embedded.desktopVersion, status.agentd.version, embedded.available);
  return status;
}

/**
 * Put the service this build carries where the setting expects it.
 *
 * On Windows that means piping the bytes through `wsl.exe` into a shell script,
 * because the destination is inside the distribution's filesystem. On a native
 * host it is a file copy, written beside the destination and renamed, so a
 * failed write never leaves a truncated `agentd` where a working one used to be.
 */
export async function installEmbeddedAgentd(
  request: ProbeRequest,
  embedded: EmbeddedService,
): Promise<WslHostStatus> {
  if (request.agentdPath.trim() === BUNDLED_AGENTD_PATH) {
    throw new Error("The bundled service runs directly. Choose a custom service to install or replace ~/.local/bin/agentd.");
  }
  if (!embedded.available || !embedded.path) {
    throw new Error(encodeConnectFailure(connectFailure("noEmbeddedAgentd")));
  }
  const { readFile } = await import("node:fs/promises");
  const bytes = await readFile(embedded.path);
  if (process.platform !== "win32") {
    const home = process.env.HOME;
    if (!home) throw new Error(encodeConnectFailure(connectFailure("installFailed", "HOME is not set")));
    const destination = join(home, ".local/bin/agentd");
    const temporary = `${destination}.synchord-new`;
    try {
      await mkdir(dirname(destination), { recursive: true });
      await writeFile(temporary, bytes);
      await chmod(temporary, 0o755);
      await rename(temporary, destination);
    } catch (error) {
      await rm(temporary, { force: true }).catch(() => undefined);
      throw new Error(encodeConnectFailure(connectFailure("installFailed", (error as Error).message)));
    }
    return await probeHost(request, embedded);
  }
  const normalized = normalizeDistro(request.distro, process.platform);
  if (!normalized.ok) throw new Error(encodeConnectFailure(connectFailure(normalized.reason)));
  const plan = wslScriptPlan(normalized.distro, AGENTD_INSTALL_SCRIPT, []);
  const captured = await runCaptured(plan.program, plan.args, 30_000, bytes);
  const stdout = decodeWslOutput(captured.stdout);
  const stderr = decodeWslOutput(captured.stderr);
  if (captured.timedOut || captured.spawnError || captured.code !== 0 || !stdout.includes("SYNCHORD_INSTALL path ")) {
    throw new Error(
      encodeConnectFailure(connectFailure("installFailed", captured.spawnError ?? `${stdout}\n${stderr}`)),
    );
  }
  return await probeHost(request, embedded);
}
