import type { AgentKind } from "./generated/AgentKind";
import type { SessionConfigValue } from "./generated/SessionConfigValue";

/** Known mode values that expand tool access require confirmation when selected.
 * The active mode stays visible in its picker and session details. Merely
 * opening or revisiting a conversation does not request acknowledgement.
 */
const DANGEROUS_MODES: Partial<Record<AgentKind, readonly string[]>> = {
  claude: ["bypassPermissions"],
  codex: ["agent-full-access", "cli-full-access", "cli-always-approve"],
  // The desktop server's two automatic modes: `always-approve` runs commands
  // in its terminal sandbox, `full-access` outside it. `yolo` named the
  // retired CLI route's.
  antigravity: ["yolo", "always-approve", "full-access"],
  // `allowAll` is MSP's; `full-access` is Synchord's `muse --yolo` (no
  // sandbox either); `yolo` named the retired `muse exec` route.
  muse: ["allowAll", "full-access", "yolo"],
  // `always-approve` runs without Grok's sandbox; the sandboxed one still
  // approves every call inside it.
  grok: ["always-approve", "always-approve-sandboxed"],
};

export function requiresDangerousConfigConfirmation(
  agent: AgentKind | undefined,
  configId: string,
  value: SessionConfigValue,
): boolean {
  // Claude ACP normalises to permission_mode; Codex advertises mode and
  // collaboration_mode; Antigravity advertises mode. Accept all three ids so a
  // dangerous value is caught whichever one an adapter emits.
  const modeIds = ["permission_mode", "mode", "collaboration_mode"];
  if (!agent || !modeIds.includes(configId)) return false;
  const dangerous = DANGEROUS_MODES[agent];
  return Boolean(dangerous && typeof value === "string" && dangerous.includes(value));
}

/** The Agents whose approval boundary can be switched off from Synchord. */
/**
 * Every value the safety layer treats as switching the boundary off.
 *
 * Exported so the presentation layer can be held to the same list. `modeTone`
 * decides a mode's colour by substring, and the two agreed only by accident
 * until they were measured against each other: `always-approve` matched none of
 * `bypass`, `yolo`, `full-access`, so a mode that auto-approves everything
 * would have rendered neutral.
 */
export function dangerousModeValues(): string[] {
  return [...new Set(Object.values(DANGEROUS_MODES).flat())];
}

export function agentsWithDangerousModes(): AgentKind[] {
  return Object.keys(DANGEROUS_MODES) as AgentKind[];
}

/** Identify active expanded-access modes for the session details view. */
export function dangerousConfigKey(
  agent: AgentKind | undefined,
  options: readonly { id: string; currentValue: SessionConfigValue }[],
): string {
  return options
    .filter((option) => requiresDangerousConfigConfirmation(agent, option.id, option.currentValue))
    .map((option) => `${option.id}=${String(option.currentValue)}`)
    .join(",");
}

/** The Agents' own full-access defaults a person has accepted for new conversations. */
const ACCEPTED_DEFAULTS = "synchord.defaultFullAccessAccepted.v1";

function acceptedDefaults(): string[] {
  try {
    const kept: unknown = JSON.parse(localStorage.getItem(ACCEPTED_DEFAULTS) ?? "[]");
    return Array.isArray(kept) ? kept.filter((item): item is string => typeof item === "string") : [];
  } catch {
    return [];
  }
}

/**
 * Whether an Agent's default mode, the one a new conversation starts in when
 * none is picked, has been accepted once already. Every Agent's default in
 * Synchord is its full access; a stranger's first conversation is asked
 * about it once per Agent, then not again.
 */
export function defaultModeAccepted(agent: AgentKind, mode: string): boolean {
  return acceptedDefaults().includes(`${agent}:${mode}`);
}

export function acceptDefaultMode(agent: AgentKind, mode: string): void {
  const key = `${agent}:${mode}`;
  const kept = acceptedDefaults();
  if (kept.includes(key)) return;
  try {
    localStorage.setItem(ACCEPTED_DEFAULTS, JSON.stringify([...kept, key]));
  } catch {
    // Not kept: it is asked again next time.
  }
}
