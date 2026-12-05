import type { TurnSegment } from "./sessionHydration";

/**
 * Where an Agent cannot fork its conversation, as its own transcript shows.
 *
 * Antigravity refuses to fork through a point where a subagent has run
 * (`session.fork`'s explanation, measured on Antigravity 2.32): a fork is
 * offered before the first turn that delegated to one, and refused from it
 * on -- said where the fork is asked for, not after a round trip that ends
 * in the service's refusal. A subagent invocation is an `agent` tool that
 * says whom it told what (`invokeSubagent`'s delegation); Antigravity's
 * browser subagent is an `agent` tool too, without one, and does not stop
 * a fork.
 */
export function firstUnforkableTurn(agent: string | undefined, turns: readonly { segments: readonly TurnSegment[] }[]): number | undefined {
  if (agent !== "antigravity") return undefined;
  const at = turns.findIndex((turn) => turn.segments.some((segment) => segment.type === "tool" && segment.tool.kind === "agent"
    && segment.tool.detail?.type === "text" && Boolean(segment.tool.detail.input?.text?.trim())));
  return at === -1 ? undefined : at;
}
