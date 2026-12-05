/**
 * Windows-host WSL discovery, parsing half.
 *
 * A port of the platform-neutral part of `wsl_host.rs`. It is separated from
 * the process calls for the same reason the Rust module was: `wsl.exe` output
 * is the awkward part -- UTF-16 with a BOM on some builds, UTF-8 on others,
 * headers in the user's display language, error text that has to be turned into
 * an actionable sentence -- and all of that can be tested from a byte array on
 * any machine.
 *
 * `agentd` never sees these types.
 */
export const MAX_DISTROS = 32;
export const MAX_DISTRO_NAME_BYTES = 64;
export const MAX_AGENTD_PATH_BYTES = 4096;
export const MAX_FAILURE_DETAIL_CHARS = 512;

export type AgentHostKind = "wsl" | "native" | "windows";
export type WslPresence = "available" | "missingWsl" | "notInstalled" | "noDistros" | "probeFailed";
export type WslDistroState = "running" | "stopped" | "installing" | "unknown";
export type AgentdProbeStatus = "unprobed" | "missing" | "notExecutable" | "found" | "unexpectedOutput" | "timedOut";

export type ConnectFailureReason =
  | "emptyPath"
  | "alreadyConnected"
  | "wslMissing"
  | "wslNotInstalled"
  | "noDistros"
  | "distroMissing"
  | "distroInvalid"
  | "agentdMissing"
  | "agentdNotExecutable"
  | "initializeTimeout"
  | "protocolMismatch"
  | "spawnFailed"
  | "noEmbeddedAgentd"
  | "installFailed"
  | "windowsServiceMissing"
  | "windowsServiceFailed"
  | "serviceChanged";

export interface WslDistro {
  name: string;
  state: WslDistroState;
  version: number;
  default: boolean;
}

export interface AgentdProbe {
  status: AgentdProbeStatus;
  path?: string;
  version?: string;
  protocolVersion?: number;
}

export interface EmbeddedAgentd {
  available: boolean;
  version: string;
  matchesInstalled: boolean;
}

export interface WslHostStatus {
  serviceSource?: "bundled" | "custom";
  hostKind: AgentHostKind;
  presence: WslPresence;
  distros: WslDistro[];
  defaultDistro?: string;
  selectedDistro?: string;
  selectedDistroFound: boolean;
  agentd: AgentdProbe;
  embedded: EmbeddedAgentd;
  detail?: string;
}

export interface ConnectFailure {
  reason: ConnectFailureReason;
  message: string;
  detail?: string;
}

const FAILURE_MESSAGES: Record<ConnectFailureReason, string> = {
  emptyPath: "agentdPath cannot be empty.",
  alreadyConnected: "agentd is already connected.",
  wslMissing: "wsl.exe was not found. Install Windows Subsystem for Linux, then restart Synchord.",
  wslNotInstalled:
    "Windows Subsystem for Linux is not installed or not enabled. Install WSL, then restart Synchord.",
  noDistros:
    "WSL has no installed distributions. Install a Linux distro such as Ubuntu, then refresh.",
  distroMissing: "The selected WSL distribution was not found. Choose an installed distro.",
  distroInvalid:
    "The WSL distribution name is invalid. Use the installed distro name, not a Windows path.",
  agentdMissing:
    "agentd was not found in this WSL distro. Check the path or install a matching agentd into ~/.local/bin.",
  agentdNotExecutable: "agentd exists but is not executable in this WSL distro.",
  initializeTimeout:
    "agentd.initialize timed out. The WSL distro may be starting, or the process is not the Synchord service.",
  protocolMismatch:
    "The installed agentd did not speak this Desktop's protocol. Install a matching agentd.",
  spawnFailed: "Synchord could not start wsl.exe to reach agentd.",
  noEmbeddedAgentd:
    "This Desktop build does not include an embedded Linux agentd. Build agentd in release, or set SYNCHORD_EMBEDDED_AGENTD to a Linux ELF.",
  installFailed:
    "Synchord could not install the embedded agentd into ~/.local/bin in this WSL distro.",
  windowsServiceMissing:
    "This Desktop build does not carry the Windows service. Run the Agents in WSL, or install a build that carries it.",
  windowsServiceFailed: "Synchord could not start its Windows service.",
  serviceChanged:
    "This is not the Synchord service this window was using: its state folder belongs to another one. Restart Synchord to use it.",
};

export function connectFailureMessage(reason: ConnectFailureReason): string {
  return FAILURE_MESSAGES[reason];
}

function boundDetail(value: string): string {
  return [...value].slice(0, MAX_FAILURE_DETAIL_CHARS).join("").replaceAll("\0", "");
}

export function connectFailure(reason: ConnectFailureReason, detail?: unknown): ConnectFailure {
  const failure: ConnectFailure = { reason, message: FAILURE_MESSAGES[reason] };
  if (detail !== undefined && detail !== null) {
    const text = boundDetail(typeof detail === "string" ? detail : String((detail as Error).message ?? detail));
    if (text.trim()) failure.detail = text;
  }
  return failure;
}

/**
 * The exact string the workbench parses back into a `ConnectFailure`.
 *
 * `wslHost.ts` in the renderer only accepts text that starts with `{` and ends
 * with `}` and carries a known reason; anything else degrades to a generic
 * spawn failure with the raw text. So this encoding is load-bearing, and the
 * Electron host has to reject with exactly this and nothing wrapped around it.
 */
export function encodeConnectFailure(failure: ConnectFailure): string {
  return JSON.stringify(failure);
}

export function validDistroName(name: string): boolean {
  const bytes = Buffer.byteLength(name, "utf8");
  return (
    bytes >= 1 &&
    bytes <= MAX_DISTRO_NAME_BYTES &&
    !name.startsWith("-") &&
    /^[A-Za-z0-9\-_.]+$/.test(name)
  );
}

export function validAgentdPath(path: string): boolean {
  const trimmed = path.trim();
  return (
    trimmed.length > 0 &&
    Buffer.byteLength(trimmed, "utf8") <= MAX_AGENTD_PATH_BYTES &&
    !trimmed.includes("\0") &&
    !trimmed.includes("\n") &&
    !trimmed.includes("\r")
  );
}

/**
 * Read the stored distribution, which only one host has.
 *
 * On Windows an invalid name has to stop the connection: it is about to be
 * passed to `wsl.exe --distribution`, and a bad one there fails obscurely. On a
 * native host the value is ignored entirely by the spawn, so validating it
 * would refuse a connection over a setting that means nothing here -- and a
 * Desktop whose settings came from a Windows install carries one.
 */
export function normalizeDistro(
  value: string | undefined,
  platform: NodeJS.Platform | string,
): { ok: true; distro?: string } | { ok: false; reason: ConnectFailureReason } {
  if (platform !== "win32") return { ok: true };
  const trimmed = value?.trim();
  if (!trimmed) return { ok: true };
  if (!validDistroName(trimmed)) return { ok: false, reason: "distroInvalid" };
  return { ok: true, distro: trimmed };
}

function decodeUtf16(bytes: Uint8Array): string | undefined {
  let body = bytes;
  let littleEndian: boolean;
  if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xfe) {
    body = bytes.subarray(2);
    littleEndian = true;
  } else if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    body = bytes.subarray(2);
    littleEndian = false;
  } else if (bytes.length >= 4 && bytes[1] === 0 && bytes[3] === 0 && bytes[0] !== 0) {
    littleEndian = true;
  } else if (bytes.length >= 4 && bytes[0] === 0 && bytes[2] === 0 && bytes[1] !== 0) {
    littleEndian = false;
  } else {
    return undefined;
  }
  if (body.length % 2 !== 0) return undefined;
  const units = new Uint16Array(body.length / 2);
  for (let index = 0; index < units.length; index += 1) {
    const first = body[index * 2];
    const second = body[index * 2 + 1];
    units[index] = littleEndian ? first | (second << 8) : second | (first << 8);
  }
  let text = "";
  for (let index = 0; index < units.length; index += 1) text += String.fromCharCode(units[index]);
  return text;
}

/**
 * `wsl.exe` answers in UTF-16 on some builds and UTF-8 on others, with or
 * without a BOM, and `--utf8` is not honoured everywhere. Guess from the bytes
 * rather than from the flag that was passed.
 */
export function decodeWslOutput(bytes: Uint8Array): string {
  if (bytes.length === 0) return "";
  const utf16 = decodeUtf16(bytes);
  if (utf16 !== undefined) return utf16;
  return Buffer.from(bytes).toString("utf8").replaceAll("\0", "");
}

function parseDistroState(value: string): WslDistroState {
  switch (value.toLowerCase()) {
    case "running":
      return "running";
    case "stopped":
      return "stopped";
    case "installing":
    case "converting":
      return "installing";
    default:
      return "unknown";
  }
}

export function parseWslList(text: string): WslDistro[] {
  const distros: WslDistro[] = [];
  for (const raw of text.split("\n")) {
    if (distros.length >= MAX_DISTROS) break;
    const line = raw.trim();
    if (!line) continue;
    const lower = line.toLowerCase();
    if (
      lower === "name" ||
      lower.startsWith("name ") ||
      lower.startsWith("windows subsystem") ||
      lower.startsWith("error") ||
      lower.startsWith("copyright")
    ) {
      continue;
    }
    const defaultMarker = line.startsWith("*");
    let rest = line.replace(/^\*+/, "").trim();
    let defaultSuffix = false;
    if (rest.endsWith("(Default)")) {
      rest = rest.slice(0, -"(Default)".length).trim();
      defaultSuffix = true;
    }
    const parts = rest.split(/\s+/).filter(Boolean);
    if (parts.length === 0) continue;
    let name: string;
    let state: WslDistroState;
    let version: number;
    const last = parts[parts.length - 1];
    if (parts.length >= 3 && /^\d{1,2}$/.test(last)) {
      version = Number.parseInt(last, 10);
      state = parseDistroState(parts[parts.length - 2]);
      name = parts.slice(0, parts.length - 2).join(" ");
    } else if (parts.length >= 2 && parseDistroState(last) !== "unknown") {
      name = parts.slice(0, parts.length - 1).join(" ");
      state = parseDistroState(last);
      version = 0;
    } else {
      name = parts.join(" ");
      state = "unknown";
      version = 0;
    }
    if (!validDistroName(name)) continue;
    distros.push({ name, state, version, default: defaultMarker || defaultSuffix });
  }
  return distros;
}

export function parseAgentdVersion(
  stdout: string,
): { path: string; version: string; protocolVersion: number } | undefined {
  let path: string | undefined;
  let found: { version: string; protocolVersion: number } | undefined;
  for (const raw of stdout.split("\n")) {
    const line = raw.trim();
    const probed = line.startsWith("SYNCHORD_PROBE path ") ? line.slice("SYNCHORD_PROBE path ".length).trim() : undefined;
    if (probed !== undefined) {
      if (validAgentdPath(probed)) path = probed;
      continue;
    }
    if (!line.startsWith("agentd ")) continue;
    const rest = line.slice("agentd ".length);
    const at = rest.indexOf(" protocol ");
    if (at === -1) continue;
    const version = rest.slice(0, at).trim();
    const protocol = rest.slice(at + " protocol ".length).trim();
    if (!version || version.length > 32) continue;
    if (!/^\d+$/.test(protocol)) continue;
    found = { version, protocolVersion: Number.parseInt(protocol, 10) };
  }
  return found ? { path: path ?? "", ...found } : undefined;
}

export function classifyWslText(text: string): ConnectFailureReason | undefined {
  const normalized = text.toLowerCase();
  if (
    normalized.includes("there is no distribution with the supplied name") ||
    normalized.includes("wsl_e_distro_not_found") ||
    normalized.includes("the specified distribution does not exist")
  ) {
    return "distroMissing";
  }
  if (
    normalized.includes("0x8007019e") ||
    normalized.includes("wsl_optional_component") ||
    normalized.includes("the windows subsystem for linux is not installed") ||
    (normalized.includes("wsl/service/createinstance") && normalized.includes("not installed"))
  ) {
    return "wslNotInstalled";
  }
  if (
    normalized.includes("no installed distributions") ||
    normalized.includes("wsl_e_default_distro_not_found") ||
    normalized.includes("has no installed distributions")
  ) {
    return "noDistros";
  }
  if (
    normalized.includes("synchord_probe missing") ||
    ((normalized.includes("not found") || normalized.includes("no such file")) && normalized.includes("agentd")) ||
    (normalized.includes("command not found") && normalized.includes("agentd"))
  ) {
    return "agentdMissing";
  }
  if (
    normalized.includes("synchord_probe not_executable") ||
    (normalized.includes("permission denied") && normalized.includes("agentd"))
  ) {
    return "agentdNotExecutable";
  }
  if (normalized.includes("cannot execute binary file")) return "protocolMismatch";
  return undefined;
}

export function classifyExit(code: number, timedOut: boolean): ConnectFailureReason {
  switch (code) {
    case 127:
    case 3:
      return "agentdMissing";
    case 2:
      return timedOut ? "agentdMissing" : "protocolMismatch";
    case 126:
    case 4:
      return "agentdNotExecutable";
    default:
      return timedOut ? "initializeTimeout" : "spawnFailed";
  }
}

export function classifyPresence(spawnNotFound: boolean, text: string, distros: WslDistro[]): WslPresence {
  if (spawnNotFound) return "missingWsl";
  switch (classifyWslText(text)) {
    case "wslMissing":
      return "missingWsl";
    case "wslNotInstalled":
      return "notInstalled";
    case "noDistros":
      return "noDistros";
    default:
      break;
  }
  if (distros.length === 0) {
    return text.toLowerCase().includes("not installed") ? "notInstalled" : "noDistros";
  }
  return "available";
}

export function wslListResultIsConclusive(stdout: string, stderr: string): boolean {
  if (parseWslList(stdout).length > 0) return true;
  const reason = classifyWslText(`${stdout}\n${stderr}`);
  return reason === "wslMissing" || reason === "wslNotInstalled" || reason === "noDistros";
}

export function embeddedAgentdFor(
  desktopVersion: string,
  installedVersion: string | undefined,
  available: boolean,
): EmbeddedAgentd {
  return {
    available,
    version: desktopVersion,
    matchesInstalled: available && installedVersion === desktopVersion,
  };
}
