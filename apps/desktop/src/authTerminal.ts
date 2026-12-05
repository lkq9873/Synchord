import type { AgentAuthState } from "./generated/AgentAuthState";
import type { AgentKind } from "./generated/AgentKind";

/** What the account window was opened for, and what has become of it. */
export interface AuthTerminalState {
  agent?: AgentKind;
  action: string;
  /** Its program has ended. */
  exited: boolean;
  /** Its program's exit status, once it has ended. */
  exitCode?: number;
  /** The Agent already read as signed in when the window opened. */
  signedInBefore: boolean;
}

/**
 * Agents whose sign-in program says by its exit status whether the sign-in
 * went through: Antigravity's is Synchord's own, which ends with 0 only when
 * it did, a change of account included (`antigravity_server/login.rs`).
 */
const EXIT_SAYS_SIGNED_IN: ReadonlySet<AgentKind> = new Set<AgentKind>(["antigravity"]);

/**
 * Whether a sign-in window has nothing more to show (signed in, and the window "said nothing"). It was opened to sign in, its
 * program has ended, the account, read again since, is signed in, and either
 * it was not signed in before or its program said the sign-in went through.
 * Otherwise -- a change of account the program does not vouch for, a
 * sign-out, a sign-in not known to have worked -- it stays open, so that what
 * the program printed can be read.
 */
export function signInFinished(window: AuthTerminalState, checking: boolean, auth: AgentAuthState | undefined): boolean {
  if (!window.exited || window.action !== "sign_in" || checking || auth !== "signed_in") return false;
  return !window.signedInBefore || (window.exitCode === 0 && window.agent !== undefined && EXIT_SAYS_SIGNED_IN.has(window.agent));
}
