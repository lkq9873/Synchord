/** The tiers an effort scale is read by, lowest first: agentd's `TIER_ORDER`. */
const TIERS = ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

function rank(value: string): number {
  // "Agent default" is a policy, not a position: it stays ahead of the scale.
  if (value === "" || value === "default") return -1;
  const at = TIERS.indexOf(value);
  return at < 0 ? TIERS.length : at;
}

/**
 * An effort scale as every surface draws it: lowest first, so that the last
 * tier, and no other, is the top one. A tier this list does not know keeps the
 * Agent's own order after the known ones; nothing is added or dropped.
 *
 * The service orders what it sends (`agent_registry::order_effort_scale`), and
 * this is the same rule where a scale is drawn, so that neither a list that
 * came another way nor an older service can turn it round: Grok Build lists
 * its tiers highest first, and twice (1.9.0, then its own notice after a
 * change, reported 2026-10-10) a conversation on Low showed the maxed label.
 */
export function orderEffortScale<T extends string | { value: string }>(levels: readonly T[]): T[] {
  const value = (level: T) => typeof level === "string" ? level : level.value;
  return levels
    .map((level, index) => ({ level, index, rank: rank(value(level)) }))
    .sort((a, b) => a.rank - b.rank || a.index - b.index)
    .map((entry) => entry.level);
}

/**
 * Codex's Ultra and Claude Code's Ultracode: in both vendors' words a mode
 * rather than a tier (as Claude's desktop app has it:
 * a switch beside the efforts, not their last stop). Codex's is still sent as
 * its effort; Claude Code's, from 2.1.329, is a switch of its own at any
 * effort (`ultracode`), and `ultracode` among an older conversation's efforts
 * is the setting it was saved with.
 */
export const ULTRACODE = "ultracode";
const ULTRA = new Set(["ultra", ULTRACODE]);
export const isUltraEffort = (value: string): boolean => ULTRA.has(value);

/** The tier an Ultra runs at: Claude's old ultracode at xhigh, Codex's Ultra at the top. */
export function ultraRunsAt<T extends { value: string }>(levels: T[], value: string): T | undefined {
  return (value === "ultracode" ? levels.find((level) => level.value === "xhigh") : undefined) ?? levels.at(-1);
}

/** The tiers of a scale, lowest first: neither "Agent default" nor an Ultra is a position. */
export function effortLevels<T extends { value: string }>(choices: readonly T[]): T[] {
  return orderEffortScale(choices).filter((choice) => choice.value !== "" && choice.value !== "default" && !ULTRA.has(choice.value));
}

/** Whether an effort is at full: the top tier of its scale, or an Ultra. */
export function effortMaxed<T extends { value: string }>(choices: readonly T[], value: string): boolean {
  const levels = effortLevels(choices);
  if (ULTRA.has(value)) return choices.some((choice) => choice.value === value);
  return levels.length > 1 && levels[levels.length - 1].value === value;
}
