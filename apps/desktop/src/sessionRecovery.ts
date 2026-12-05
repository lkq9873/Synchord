import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { UiText } from "./i18n";
/**
 * Reading the one failure that is a question rather than an error.
 *
 * An earlier decision established that a conversation with no turns does not exist on the
 * Agent's side, so `session/load` failing is the common case, not an anomaly.
 * An earlier change turns it into an explicit choice: agentd refuses the open with its own
 * code, the Desktop asks, and only an answered question sends
 * `allowReplacement`.
 *
 * The Windows bridge hands RPC failures to the frontend as
 * `error.to_string()`, so the structured code survives only as text. Matching
 * the code — anchored, not searched — keeps this a check on the contract
 * rather than on prose that translation or rewording would break.
 */

/** agentd's code for "recovery failed, and a replacement is available". */
export const SESSION_RECOVERY_REPLACEABLE = -32005;

const PREFIX = `remote RPC error ${SESSION_RECOVERY_REPLACEABLE}: `;

/**
 * The Agent's own account of why recovery failed, or undefined when this is an
 * ordinary failure that no choice can resolve.
 */
export function replaceableRecoveryDetail(message: string): string | undefined {
  if (!message.startsWith(PREFIX)) return undefined;
  const detail = message.slice(PREFIX.length).trim();
  return detail.length > 0 ? detail : undefined;
}

/** Report lost context, interrupted work or dropped approvals. A successful
 * open is routine, including switching back to an already-live conversation.
 * One read from its record resumed nothing yet, and lost nothing.
 */
export function recoveryNotice(
  opened: Pick<
    CreateSessionResponse,
    "openedExisting" | "nativeResumed" | "interruptedTurn" | "pendingApprovalsDropped" | "dormant"
  >,
  text: Pick<UiText["recovery"], "fresh" | "interrupted" | "approvalDropped">,
): string | undefined {
  const parts: string[] = [];
  if (opened.openedExisting && !opened.nativeResumed && !opened.dormant) parts.push(text.fresh);
  if (opened.interruptedTurn) parts.push(text.interrupted);
  if (opened.pendingApprovalsDropped) parts.push(text.approvalDropped);
  return parts.length > 0 ? parts.join(" ") : undefined;
}
