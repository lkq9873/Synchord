export type WslPresence = "available" | "missingWsl" | "notInstalled" | "noDistros" | "probeFailed";
export type WslDistroState = "running" | "stopped" | "installing" | "unknown";
export type AgentdProbeStatus =
  | "unprobed"
  | "missing"
  | "notExecutable"
  | "found"
  | "unexpectedOutput"
  | "timedOut";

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

/**
 * Which kind of machine the Agents run on.
 *
 * `wsl` reaches them through `wsl.exe` and has a distribution to choose;
 * `native` is already that machine and has none; `windows` is a Windows
 * desktop running them on Windows itself, with the service it carries, and no distribution either. The Desktop asks so
 * it can stop offering a choice that does not exist rather than showing an
 * empty one.
 */
export type AgentHostKind = "wsl" | "native" | "windows";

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

const CONNECT_FAILURE_REASONS = new Set<ConnectFailureReason>([
  "emptyPath",
  "alreadyConnected",
  "wslMissing",
  "wslNotInstalled",
  "noDistros",
  "distroMissing",
  "distroInvalid",
  "agentdMissing",
  "agentdNotExecutable",
  "initializeTimeout",
  "protocolMismatch",
  "spawnFailed",
  "noEmbeddedAgentd",
  "installFailed",
  "windowsServiceMissing",
  "windowsServiceFailed",
  "serviceChanged",
]);

function asText(cause: unknown): string {
  if (typeof cause === "string") return cause;
  if (cause instanceof Error) return cause.message;
  if (cause && typeof cause === "object" && "message" in cause && typeof (cause as { message: unknown }).message === "string") {
    return (cause as { message: string }).message;
  }
  return String(cause);
}

function looksLikeJsonObject(value: string): boolean {
  const trimmed = value.trim();
  return trimmed.startsWith("{") && trimmed.endsWith("}");
}

export function parseConnectFailure(cause: unknown): ConnectFailure {
  const text = asText(cause);
  if (looksLikeJsonObject(text)) {
    try {
      const parsed = JSON.parse(text) as Partial<ConnectFailure>;
      if (typeof parsed.reason === "string" && CONNECT_FAILURE_REASONS.has(parsed.reason) && typeof parsed.message === "string" && parsed.message.trim()) {
        return {
          reason: parsed.reason,
          message: parsed.message,
          detail: typeof parsed.detail === "string" && parsed.detail.trim() ? parsed.detail : undefined,
        };
      }
    } catch {
      // Fall through to a generic failure rather than crashing the workbench.
    }
  }
  return { reason: "spawnFailed", message: text.trim() || "Synchord could not start wsl.exe to reach agentd." };
}

/**
 * The service the last window left can still be closing its conversations
 * when the next window starts: it keeps the state's lock for up to 15 s after
 * its window went (agentd's `CLOSE_TIMEOUT`), longer than a new service waits
 * for it (5 s), and the window quits after 3 s whether it has gone or not.
 * A start meeting it tries again, as a person pressing Connect would, rather
 * than saying another service owns the state.
 */
export const PREVIOUS_SERVICE_TRIES = 5;
export const PREVIOUS_SERVICE_WAIT_MS = 4000;

/** A start refused because another service still holds the state's lock. */
export function previousServiceClosing(cause: unknown): boolean {
  const failure = parseConnectFailure(cause);
  return `${failure.message} ${failure.detail ?? ""}`.includes("another Synchord service is already using");
}

/** `connect`, again after `beforeRetry` and a wait while the previous service is still closing. */
export async function connectOncePreviousServiceGone<T>(
  connect: () => Promise<T>,
  beforeRetry: () => Promise<void>,
  waitMs: number = PREVIOUS_SERVICE_WAIT_MS,
  tries: number = PREVIOUS_SERVICE_TRIES,
): Promise<T> {
  for (let attempt = 1; ; attempt += 1) {
    try {
      return await connect();
    } catch (cause) {
      if (attempt >= tries || !previousServiceClosing(cause)) throw cause;
      await beforeRetry();
      await new Promise((resolve) => setTimeout(resolve, waitMs));
    }
  }
}

/** `translate` puts the host's sentence in the reader's language (serviceText.ts); its technical detail stays as reported. */
export function connectFailureMessage(cause: unknown, translate: (text: string) => string = (text) => text): string {
  const failure = parseConnectFailure(cause);
  const message = translate(failure.message);
  return failure.detail && failure.detail !== failure.message ? `${message} ${failure.detail}` : message;
}

export function distroOptionLabel(distro: WslDistro): string {
  const state = distro.state === "unknown" ? undefined : distro.state;
  const tags = [state, distro.default ? "default" : undefined, distro.version > 0 ? `WSL ${distro.version}` : undefined].filter(Boolean);
  return tags.length > 0 ? `${distro.name} (${tags.join(", ")})` : distro.name;
}

export function canInstallEmbedded(status: WslHostStatus): boolean {
  return status.serviceSource !== "bundled" && status.presence === "available" && status.embedded.available && !status.embedded.matchesInstalled;
}

export function hostStatusSummary(status: WslHostStatus): string {
  switch (status.presence) {
    case "missingWsl":
      return "wsl.exe was not found. Install Windows Subsystem for Linux, then restart Synchord.";
    case "notInstalled":
      return "Windows Subsystem for Linux is not installed or not enabled.";
    case "noDistros":
      return "WSL has no installed distributions.";
    case "probeFailed":
      return status.detail ?? "Synchord could not list WSL distributions.";
    case "available":
      break;
  }
  if (status.selectedDistro && !status.selectedDistroFound) {
    return `WSL distribution ${status.selectedDistro} was not found.`;
  }
  // "in this WSL distro" is where it is on Windows and a lie on a host that
  // runs the Agents itself, and this is the message a user sees before their
  // first successful connection -- exactly when a wrong place to look costs
  // the most.
  // Each sentence whole, so that serviceText can say it in the reader's language.
  const wsl = status.hostKind === "wsl";
  switch (status.agentd.status) {
    case "missing":
      return status.detail ? connectFailureMessage(status.detail)
        : wsl ? "agentd was not found in this WSL distro." : "agentd was not found at this path.";
    case "notExecutable":
      return wsl ? "agentd exists but is not executable in this WSL distro." : "agentd exists but is not executable at this path.";
    case "timedOut":
      return "Probing agentd timed out.";
    case "unexpectedOutput":
      return "The file at this path did not report a Synchord agentd version.";
    case "found": {
      const version = status.agentd.version ? `agentd ${status.agentd.version}` : "agentd";
      const protocol = status.agentd.protocolVersion != null ? ` · protocol ${status.agentd.protocolVersion}` : "";
      const path = status.agentd.path ? ` at ${status.agentd.path}` : "";
      const match = status.embedded.available && !status.embedded.matchesInstalled
        ? ` · Desktop embeds ${status.embedded.version}`
        : "";
      return `${version}${protocol}${path}${match}`;
    }
    case "unprobed":
      return status.detail
        ?? (status.hostKind === "wsl"
          ? "WSL is available. Connect to start agentd."
          : "Connect to start agentd.");
  }
}

/**
 * Whether the summary above reports a fault rather than a working host.
 *
 * Two callers ask this question and used to answer it separately: the settings
 * dialog checked `notExecutable`, the rail's connection drawer did not, so the
 * same host produced a red notice in one place and a neutral one in the other.
 * A predicate beside the summary it classifies keeps the two readings identical
 * and gives a third caller somewhere to join.
 */
export function hostStatusIsError(status: WslHostStatus): boolean {
  if (status.presence !== "available") return true;
  if (status.selectedDistro && !status.selectedDistroFound) return true;
  return ["missing", "notExecutable", "timedOut", "unexpectedOutput"].includes(status.agentd.status);
}
