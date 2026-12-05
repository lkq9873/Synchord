import type { SessionSnapshot } from "./generated/SessionSnapshot";
import type { StartTurnResponse } from "./generated/StartTurnResponse";

/**
 * Whether the composer may inject a follow-up into the turn that is running.
 *
 * The decision belongs to the Agent process, which advertises the ACP steering
 * wire protocol at initialize; `agentd` records that on the snapshot. Asking
 * the Agent's name instead — `agent.id === "codex"` — read a per-transport
 * capability as a per-Agent fact, so Claude over its preferred ACP transport
 * had steering hidden even though its wrapper answers `_session/steering`.
 *
 * Both halves are required: an Agent that can steer has nothing to steer while
 * it is idle, and the composer sends a normal prompt then.
 */
export function canSteerTurn(
  snapshot: SessionSnapshot | undefined,
  turn: StartTurnResponse | undefined,
): boolean {
  return Boolean(snapshot?.acceptsTurnSteering) && Boolean(turn);
}
