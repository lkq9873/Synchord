export type AgentIssueKind = "authentication" | "quota" | "model" | "permission" | "workspace" | "conflict" | "network" | "native_state" | "timeout" | "protocol" | "process" | "unknown";

/**
 * The eighteen conditions this classifier can name.
 *
 * A key rather than a sentence, so the wording lives in the resource layer and
 * this module stays a classifier. It used to return the English title and
 * action inline, which is why `i18nCoverage` named this file: seventeen
 * title/action pairs -- the entire text a reader gets when an Agent fails --
 * were never localised and no check could see them, because the ratchet globs
 * components and this is logic.
 *
 * Finer than `kind`: three transports are all `process` and three conditions
 * are all `native_state`, and each of those needs its own words.
 */
export type AgentIssue =
  | "transportRetired"
  | "conversationGone"
  | "signInRequired"
  | "antigravitySignInRequired"
  | "quotaReached"
  | "modelUnavailable"
  | "policyDenied"
  | "workspaceConflict"
  | "workspaceUnavailable"
  | "museWslTrust"
  | "codexStateUpdating"
  | "nativeStateBusy"
  | "modelCapacity"
  | "providerUnavailable"
  | "operationTimedOut"
  | "protocolFailed"
  | "processExited"
  | "unknownFailure";

export interface ActionableAgentError {
  kind: AgentIssueKind;
  issue: AgentIssue;
  retryable: boolean;
}

function includesAny(value: string, phrases: string[]): boolean {
  return phrases.some((phrase) => value.includes(phrase));
}

export function classifyAgentError(message: string): ActionableAgentError {
  const normalized = message.toLocaleLowerCase();
  if (includesAny(normalized, ["transport has been retired", "official antigravity acp is not installed", "synchord_antigravity_acp_path", "official codex acp wrapper is not installed", "synchord_codex_acp_path", "official claude code acp wrapper is not installed", "synchord_claude_acp_path"])) {
    return { kind: "process", issue: "transportRetired", retryable: false };
  }
  // Muse Code 1.4.24 on Windows cannot trust a folder inside WSL: trusted --
  // by Full access's `--trust-workspace` or a stored record -- it refuses the
  // session. Only with a WSL path in
  // the words: the copy says WSL, and another share is not measured.
  if (normalized.includes("workspace trust target is unavailable or changed") && /\\\\wsl(\.localhost|\$)\\/.test(normalized)) {
    return { kind: "workspace", issue: "museWslTrust", retryable: false };
  }
  // An earlier decision made this a question rather than an error: opening the session again
  // offers to continue under a fresh Agent conversation, so the ordinary path
  // never reaches this classifier. It stays as the fallback for a recovery
  // failure that arrives somewhere without that choice -- the action names the
  // choice rather than leaving deletion as the only move, which is what earlier
  // changes left behind.
  if (includesAny(normalized, ["could not recover conversation", "will not replace the agent conversation"])) {
    return {
      kind: "native_state",
      issue: "conversationGone",
      retryable: false,
    };
  }
  // Antigravity's conversations run on its desktop server, which keeps a
  // sign-in of its own. The general advice names the Agent's CLI, and a
  // reader signed in there already would be sent to do it again for nothing.
  if (normalized.includes("antigravity is not signed in")) {
    return { kind: "authentication", issue: "antigravitySignInRequired", retryable: false };
  }
  // Claude Code 2.1.306 ends a turn whose sign-in lapsed with "Failed to
  // authenticate: OAuth session expired and could not be refreshed", and its
  // other sign-in failures with "Please run /login".
  if (includesAny(normalized, ["not logged in", "is not signed in", "login required", "sign in required", "authentication required", "unauthorized", "invalid api key", "oauth token expired", "failed to authenticate", "please run /login"])) {
    return { kind: "authentication", issue: "signInRequired", retryable: false };
  }
  // Claude Code names the limit it hit and when it resets: "You've hit your
  // session limit · resets 11:10am (Asia/Tokyo)" (2.1.306, read as an unknown
  // failure until 2026-10-24), its weekly, spend and fast limits alike, and
  // "You've reached your Fable limit".
  if (/you['\u2019]ve (hit|reached) your [^\n]*limit/.test(normalized)
    || includesAny(normalized, ["quota", "rate limit", "rate_limit", "usage limit", "credits exhausted", "credit balance", "billing limit", "too many requests", "status 429", "http 429"])) {
    return { kind: "quota", issue: "quotaReached", retryable: false };
  }
  if (includesAny(normalized, ["unknown model", "model not found", "unsupported model", "model is unavailable", "no access to model", "does not have access to model"])) {
    return { kind: "model", issue: "modelUnavailable", retryable: false };
  }
  if (includesAny(normalized, ["permission denied", "policy denied", "not allowed by policy", "approval denied", "permission request denied"])) {
    return { kind: "permission", issue: "policyDenied", retryable: false };
  }
  if (includesAny(normalized, ["another live agent turn is already running in this workspace", "workspace conflict"])) {
    return { kind: "conflict", issue: "workspaceConflict", retryable: false };
  }
  if (includesAny(normalized, ["workspace not found", "working directory", "invalid workspace", "invalid cwd", "no such file or directory"])) {
    return { kind: "workspace", issue: "workspaceUnavailable", retryable: false };
  }
  if (includesAny(normalized, ["sqlite state runtime", "codex state is temporarily unavailable", "codex state initialization is temporarily unavailable"])) {
    return { kind: "native_state", issue: "codexStateUpdating", retryable: true };
  }
  if (includesAny(normalized, ["state runtime is busy", "database is locked"])) {
    return { kind: "native_state", issue: "nativeStateBusy", retryable: true };
  }
  // Antigravity's own words for Google's capacity running out, seen after a
  // complete reply: "UNAVAILABLE (code 503): No capacity available for model".
  if (includesAny(normalized, ["no capacity available", "code 503)", "model is overloaded", "overloaded_error"])) {
    return { kind: "model", issue: "modelCapacity", retryable: true };
  }
  if (includesAny(normalized, ["network error", "provider unavailable", "service unavailable", "connection timed out", "dns error", "status 503", "http 503"])) {
    return { kind: "network", issue: "providerUnavailable", retryable: true };
  }
  if (normalized.includes("timed out") || normalized.includes("timeout")) {
    return { kind: "timeout", issue: "operationTimedOut", retryable: true };
  }
  if (includesAny(normalized, ["protocol error", "rpc connection closed", "invalid json", "protocol incompatibility"])) {
    return { kind: "protocol", issue: "protocolFailed", retryable: false };
  }
  if (includesAny(normalized, ["agent_exited", "agent exited", "process exited", "failed to launch"])) {
    return { kind: "process", issue: "processExited", retryable: true };
  }
  return { kind: "unknown", issue: "unknownFailure", retryable: false };
}
