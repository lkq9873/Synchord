import type { ContextUsage } from "./generated/ContextUsage";
import type { SessionEvent } from "./generated/SessionEvent";

export interface ContextReading {
  used: number;
  size: number;
  /** 0…1. Clamped, because an Agent may report a turn that overran its window. */
  fraction: number;
}

/**
 * The context reading to show, or nothing at all.
 *
 * Nothing is the common case and it has to stay drawable-as-absent: Antigravity
 * reports per-step tokens but no window, and Muse reports neither, so a control
 * that always renders would show those two Agents a ring against a number
 * nobody has. Two of five Agents can never fill this in.
 *
 * The snapshot carries the last reading so a reopened session has one before
 * its next turn ends; events override it because they are newer.
 */
export function latestContextUsage(
  snapshot: ContextUsage | null | undefined,
  events: readonly SessionEvent[],
): ContextReading | undefined {
  let latest: ContextUsage | undefined = snapshot ?? undefined;
  for (const event of events) {
    if (event.event.type === "context_usage") latest = { used: event.event.used, size: event.event.size };
  }
  if (!latest || !(latest.size > 0) || latest.used < 0) return undefined;
  return { used: latest.used, size: latest.size, fraction: Math.max(0, Math.min(1, latest.used / latest.size)) };
}

/** Compact token counts: 53000 -> "53k". Whole numbers below 1000. */
export function formatTokens(value: number): string {
  if (value < 1000) return String(Math.max(0, Math.round(value)));
  if (value < 1_000_000) {
    const thousands = value / 1000;
    return `${thousands < 10 ? thousands.toFixed(1).replace(/\.0$/, "") : Math.round(thousands)}k`;
  }
  const millions = value / 1_000_000;
  return `${millions < 10 ? millions.toFixed(1).replace(/\.0$/, "") : Math.round(millions)}M`;
}

/**
 * How full is "getting full". Only the colour depends on this; the number is
 * always exact, so a threshold being wrong misleads nobody about the reading.
 */
export function contextTone(fraction: number): "neutral" | "warning" | "danger" {
  if (fraction >= 0.9) return "danger";
  if (fraction >= 0.75) return "warning";
  return "neutral";
}
