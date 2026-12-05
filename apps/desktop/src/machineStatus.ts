import type { AgentQuotaWindow } from "./generated/AgentQuotaWindow";
import type { ApprovalRequest } from "./generated/ApprovalRequest";
import type { SessionEventKind } from "./generated/SessionEventKind";
import { fullestWindow } from "./quotaReadings";
import type { LiveSessionActivity } from "./useConnectionSessionRuntime";

export type ConnectionState = "disconnected" | "connecting" | "connected";
export type CompanionSessionState = "idle" | "thinking" | "tool" | "approval" | "completed" | "error" | "exited";
export type SessionPhase = "thinking" | "tool" | "message" | "error" | "completed" | "cancelled";

export interface MachineSessionInput {
  sessionId: string;
  agent: string;
  displayName: string;
  title: string;
}

export interface MachineSessionStatus {
  sessionId: string;
  agent: string;
  displayName: string;
  title: string;
  state: CompanionSessionState;
}

export interface MachineApprovalOption {
  optionId: string;
  label: string;
}

/**
 * An approval a conversation waits for, as the companion shows it (answered from the companion too). The call is said in one line
 * so it can be decided there; anything it asks beyond the call itself is
 * left to the workbench, which shows all of it.
 */
export interface MachineApproval {
  sessionId: string;
  approvalId: string;
  title: string;
  /** The call in one line: its command, the files it changes, the tool it runs. */
  detail?: string;
  options: MachineApprovalOption[];
  /** Nothing beyond the call: no further access, no plan, no words wanted. */
  simple: boolean;
}

/**
 * Tokens an Agent's own records on this computer say it used today
 * (`usage.today`); `partial` when some records could not be read, so the
 * number may be low. An Agent with no reading is left out, never shown as 0.
 */
export interface MachineTodayUsage {
  agent: string;
  displayName: string;
  tokens: number;
  partial: boolean;
}

/** The most used allowance window an Agent's account was last read with. */
export interface MachineAllowance {
  agent: string;
  displayName: string;
  label: string;
  usedPercent: number;
}

export interface MachineStatus {
  connection: ConnectionState;
  liveCount: number;
  pendingApprovals: number;
  sessions: MachineSessionStatus[];
  approvals?: MachineApproval[];
  allowances?: MachineAllowance[];
  today?: MachineTodayUsage[];
  /** A review or a contest is at work. */
  reviewing?: boolean;
}

const MAX_SESSIONS = 8;
const MAX_ID = 128;
const MAX_AGENT = 32;
const MAX_LABEL = 80;
const MAX_APPROVALS = 4;
const MAX_OPTIONS = 4;
const MAX_DETAIL = 200;
const MAX_OPTION_LABEL = 40;
const MAX_ALLOWANCES = 5;

export const EMPTY_MACHINE_STATUS: MachineStatus = {
  connection: "disconnected",
  liveCount: 0,
  pendingApprovals: 0,
  sessions: [],
};

export function phaseFromEvent(event: SessionEventKind): SessionPhase | undefined {
  switch (event.type) {
    case "agent_thought_chunk":
    case "agent_thought_snapshot":
      return "thinking";
    case "tool_call":
      return "tool";
    case "agent_message_chunk":
    case "agent_message_snapshot":
    case "command_output":
      return "message";
    case "protocol_error":
      return "error";
    case "turn_completed":
      if (event.status === "failed") return "error";
      if (event.status === "cancelled") return "cancelled";
      return "completed";
    default:
      return undefined;
  }
}

export function companionState(
  activity: LiveSessionActivity | undefined,
  phase: SessionPhase | undefined,
): CompanionSessionState {
  if (activity === "exited") return "exited";
  if (activity === "waiting_approval") return "approval";
  if (activity === "running") {
    if (phase === "tool") return "tool";
    return "thinking";
  }
  if (phase === "error") return "error";
  if (phase === "completed") return "completed";
  return "idle";
}

function boundLabel(value: string, maximum: number): string {
  const trimmed = value.replaceAll("\0", "").trim();
  return trimmed.length <= maximum ? trimmed : trimmed.slice(0, maximum);
}

export function sanitizeMachineStatus(value: MachineStatus): MachineStatus {
  const connection = value.connection === "connecting" || value.connection === "connected" || value.connection === "disconnected"
    ? value.connection
    : "disconnected";
  const liveCount = Number.isInteger(value.liveCount) ? Math.min(Math.max(value.liveCount, 0), MAX_SESSIONS) : 0;
  const pendingApprovals = Number.isInteger(value.pendingApprovals) ? Math.min(Math.max(value.pendingApprovals, 0), 32) : 0;
  const sessions = value.sessions.slice(0, MAX_SESSIONS).flatMap((session) => {
    if (!session.sessionId || session.sessionId.length > MAX_ID || session.sessionId.includes("\0")) return [];
    if (!session.agent || session.agent.length > MAX_AGENT || session.agent.includes("\0")) return [];
    const state: CompanionSessionState = ["idle", "thinking", "tool", "approval", "completed", "error", "exited"].includes(session.state)
      ? session.state
      : "idle";
    return [{
      sessionId: session.sessionId,
      agent: session.agent,
      displayName: boundLabel(session.displayName, MAX_LABEL) || session.agent,
      title: boundLabel(session.title, MAX_LABEL) || session.sessionId,
      state,
    }];
  });
  const shown = new Set(sessions.map((session) => session.sessionId));
  const approvals = (Array.isArray(value.approvals) ? value.approvals : []).flatMap((approval) => {
    if (!approval || !shown.has(approval.sessionId) || !validId(approval.approvalId)) return [];
    const options = (Array.isArray(approval.options) ? approval.options : []).slice(0, MAX_OPTIONS).flatMap((option) =>
      option && validId(option.optionId) && typeof option.label === "string" && option.label.trim() ? [{ optionId: option.optionId, label: boundLabel(option.label, MAX_OPTION_LABEL) }] : []);
    const detail = typeof approval.detail === "string" ? boundLabel(approval.detail.replace(/\s+/g, " "), MAX_DETAIL) : "";
    return [{
      sessionId: approval.sessionId,
      approvalId: approval.approvalId,
      title: typeof approval.title === "string" ? boundLabel(approval.title, MAX_LABEL) : "",
      ...(detail ? { detail } : {}),
      options,
      simple: approval.simple === true && options.length > 0,
    }];
  }).slice(0, MAX_APPROVALS);
  const allowances = (Array.isArray(value.allowances) ? value.allowances : []).flatMap((allowance) => {
    if (!allowance || typeof allowance.agent !== "string" || !allowance.agent || allowance.agent.length > MAX_AGENT || allowance.agent.includes("\0")) return [];
    if (!Number.isInteger(allowance.usedPercent) || allowance.usedPercent < 0 || allowance.usedPercent > 100) return [];
    return [{
      agent: allowance.agent,
      displayName: (typeof allowance.displayName === "string" && boundLabel(allowance.displayName, MAX_LABEL)) || allowance.agent,
      label: typeof allowance.label === "string" ? boundLabel(allowance.label, MAX_OPTION_LABEL) : "",
      usedPercent: allowance.usedPercent,
    }];
  }).slice(0, MAX_ALLOWANCES);
  const today = (Array.isArray(value.today) ? value.today : []).flatMap((usage) => {
    if (!usage || typeof usage.agent !== "string" || !usage.agent || usage.agent.length > MAX_AGENT || usage.agent.includes("\0")) return [];
    if (typeof usage.tokens !== "number" || !Number.isFinite(usage.tokens) || usage.tokens < 0) return [];
    return [{
      agent: usage.agent,
      displayName: (typeof usage.displayName === "string" && boundLabel(usage.displayName, MAX_LABEL)) || usage.agent,
      tokens: Math.round(usage.tokens),
      partial: usage.partial === true,
    }];
  }).slice(0, MAX_ALLOWANCES);
  return { connection, liveCount, pendingApprovals, sessions, approvals, allowances, today, reviewing: value.reviewing === true };
}

function validId(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= MAX_ID && !value.includes("\0");
}

/**
 * The approval as the companion shows it: its call in one line, and whether
 * it asks for anything beyond that call.
 */
export function machineApproval(request: ApprovalRequest): MachineApproval {
  const detail = request.detail;
  const tool = detail?.tool;
  const line = tool?.type === "command" ? tool.command
    : tool?.type === "file_changes" ? [...tool.changes.slice(0, 3).map((change) => change.path), ...(tool.changes.length > 3 ? [`+${tool.changes.length - 3}`] : [])].join(", ")
    : tool?.type === "mcp" ? `${tool.server} · ${tool.tool}`
    : detail?.reason;
  return {
    sessionId: request.sessionId,
    approvalId: request.approvalId,
    title: request.title,
    ...(line ? { detail: line } : {}),
    options: request.options.map((option) => ({ optionId: option.optionId, label: option.label })),
    simple: !detail?.escalations?.length && !detail?.omittedEscalations && !detail?.plan && !detail?.feedbackOption,
  };
}

/** Each Agent's most used window, as its account was last read. */
export function machineAllowances(agents: readonly { agent: string; displayName: string; quotas?: readonly AgentQuotaWindow[] }[]): MachineAllowance[] {
  return agents.flatMap(({ agent, displayName, quotas }) => {
    const most = fullestWindow(quotas ?? []);
    return most ? [{ agent, displayName, label: most.quota.label, usedPercent: most.usedPercent }] : [];
  });
}

export function projectMachineStatus(input: {
  connection: ConnectionState;
  liveSessionIds: Iterable<string>;
  activity: Record<string, LiveSessionActivity>;
  phases: Record<string, SessionPhase>;
  pendingApprovals: number;
  sessions: MachineSessionInput[];
  approvals?: readonly ApprovalRequest[];
  allowances?: MachineAllowance[];
  today?: MachineTodayUsage[];
  reviewing?: boolean;
}): MachineStatus {
  const live = new Set(input.liveSessionIds);
  const sessions = input.sessions
    .filter((session) => live.has(session.sessionId))
    .slice(0, MAX_SESSIONS)
    .map((session) => ({
      sessionId: session.sessionId,
      agent: boundLabel(session.agent, MAX_AGENT) || "agent",
      displayName: boundLabel(session.displayName, MAX_LABEL) || boundLabel(session.agent, MAX_AGENT),
      title: boundLabel(session.title, MAX_LABEL) || session.sessionId,
      state: companionState(input.activity[session.sessionId], input.phases[session.sessionId]),
    }));
  return sanitizeMachineStatus({
    connection: input.connection,
    liveCount: live.size,
    pendingApprovals: input.pendingApprovals,
    sessions,
    approvals: (input.approvals ?? []).map(machineApproval),
    allowances: input.allowances ?? [],
    today: input.today ?? [],
    reviewing: input.reviewing ?? false,
  });
}

export function attentionEvents(previous: MachineStatus | undefined, next: MachineStatus): Array<"approval" | "error"> {
  const prior = new Map((previous?.sessions ?? []).map((session) => [session.sessionId, session.state]));
  const events: Array<"approval" | "error"> = [];
  for (const session of next.sessions) {
    if (session.state === prior.get(session.sessionId)) continue;
    if (session.state === "approval" || session.state === "error") events.push(session.state);
  }
  return events;
}
