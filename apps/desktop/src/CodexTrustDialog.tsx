import type { CodexProjectTrustDecision } from "./generated/CodexProjectTrustDecision";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";

/** agentd's code for a Codex folder whose trust is not decided yet: the person is asked first. */
export const CODEX_TRUST_REQUIRED = -32056;

/** What a folder's trust question carries, as `session.create` refused it; none for any other refusal. */
export interface CodexTrustRequest {
  workspacePath: string;
  projectPaths: string[];
}

export function codexTrustRequest(cause: unknown): CodexTrustRequest | undefined {
  const error = cause as { code?: unknown; data?: unknown } | null | undefined;
  if (!error || error.code !== CODEX_TRUST_REQUIRED) return undefined;
  const data = error.data as { workspacePath?: unknown; projectPaths?: unknown } | null | undefined;
  if (typeof data?.workspacePath !== "string" || !Array.isArray(data.projectPaths)) return undefined;
  const projectPaths = data.projectPaths.filter((each): each is string => typeof each === "string");
  return projectPaths.length === data.projectPaths.length ? { workspacePath: data.workspacePath, projectPaths } : undefined;
}

/**
 * Codex's own question, asked as its CLI asks it before the first
 * conversation in a folder (round 11's F8): a folder whose trust is not
 * decided and that has a `.codex` of its own brings Codex project settings,
 * hooks and rules, which Codex loads only in a trusted folder. Trusting opens
 * the conversation with them; the other answer records the folder as
 * untrusted and opens it without them. Either is Codex's own record, so it is
 * asked once. The answer starts the conversation again, and what goes wrong
 * then is said where a start's failure always is.
 */
export function CodexTrustDialog({ request, onClose, onAnswer }: {
  request: CodexTrustRequest;
  onClose: () => void;
  onAnswer: (decision: CodexProjectTrustDecision) => void;
}) {
  const text = useUiText().codexTrust;
  const common = useUiText().common;
  const dialogRef = useModalBehavior(true, onClose);
  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="codex-trust-title" aria-modal="true" className="approval-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <span className="kicker">Codex</span>
        <h2 id="codex-trust-title">{text.title}</h2>
        <p>{text.body}</p>
        <ul className="codex-trust-paths">{request.projectPaths.map((path) => <li key={path}><code>{path}</code></li>)}</ul>
        <p className="rewind-note">{text.remembered}</p>
        <div className="approval-actions">
          <button className="button primary" onClick={() => onAnswer("trusted")} type="button">{text.trust}</button>
          <button className="button secondary" onClick={() => onAnswer("untrusted")} type="button">{text.untrusted}</button>
          <button className="button ghost" onClick={onClose} type="button">{common.cancel}</button>
        </div>
      </div>
    </div>
  );
}
