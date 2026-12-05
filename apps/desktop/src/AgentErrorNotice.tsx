import type { ActionableAgentError } from "./agentErrors";
import { useUiText } from "./locale";

/**
 * The whole of what a reader is told when an Agent fails.
 *
 * `classifyAgentError` used to return the English title and action inline, so
 * seventeen pairs of the most consequential copy in the product sat outside the
 * resource layer where nothing could see them -- `i18nCoverage`'s ratchet globs
 * components, and a classifier is not one. It returns an issue key now and the
 * words are looked up here, which is the only place they are rendered.
 */
export function AgentErrorNotice({ error, message, onCheckHealth, afterReply = false, allowanceResets = 0 }: {
  error: ActionableAgentError;
  message: string;
  onCheckHealth: () => void;
  /** How many resets of its allowance the Agent's account holds, as last read. */
  allowanceResets?: number;
  /** The turn's reply had arrived before it failed. */
  afterReply?: boolean;
}) {
  const text = useUiText();
  const copy = text.agentErrors;
  const issue = copy[error.issue];
  // An allowance that ran out, and a reset the account holds: said here,
  // used on the usage page, where it is asked twice.
  const reset = error.kind === "quota" && allowanceResets > 0;

  return (
    <div className={`agent-error-notice ${error.kind}`} role="alert">
      <strong>{issue.title}</strong>
      <p>{afterReply ? `${copy.afterReply} ${issue.action}` : issue.action}</p>
      {reset && <p className="agent-error-resets">{text.allowanceResets.inConversation(allowanceResets)}</p>}
      <div className="agent-error-actions">
        <button className="text-button" onClick={onCheckHealth} type="button">{reset ? text.allowanceResets.open : copy.checkHealth}</button>
        <details><summary>{copy.nativeDetail}</summary><pre>{message}</pre></details>
      </div>
    </div>
  );
}
