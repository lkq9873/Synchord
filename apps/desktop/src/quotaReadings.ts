import type { AgentQuotaWindow } from "./generated/AgentQuotaWindow";

/**
 * An allowance's readings, without a picture of them: what is used of a
 * window, when it resets, in which order a conversation's windows come. The
 * desktop's meters and the Android app's usage sheet both read them.
 */
const UNIX_RESET = /^Unix\s+(\d+)$/;
const ISO_RESET = /^\d{4}-\d{2}-\d{2}(?:T\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?$/;

function validPercent(value: unknown): number | undefined {
  if (typeof value !== "number" || !Number.isFinite(value)) return undefined;
  if (value < 0 || value > 100) return undefined;
  return Math.round(value);
}

export function quotaRemainingPercent(quota: AgentQuotaWindow): number | undefined {
  const remaining = validPercent(quota.remainingPercent);
  if (remaining !== undefined) return remaining;
  const used = validPercent(quota.usedPercent);
  if (used === undefined) return undefined;
  return 100 - used;
}

/**
 * The used share of a window, the one way Synchord shows an allowance (the ring and Usage and accounts had read as each other's
 * complement).
 */
export function quotaUsedPercent(quota: AgentQuotaWindow): number | undefined {
  const remaining = quotaRemainingPercent(quota);
  return remaining === undefined ? undefined : 100 - remaining;
}

/**
 * The window nearest its limit: the most used one the Agent measured, the
 * first of equals; none measured, none (never "0% used"). The companion's
 * allowance and the phone's account list both name it.
 */
export function fullestWindow<T extends AgentQuotaWindow>(quotas: readonly T[]): { quota: T; usedPercent: number } | undefined {
  let most: { quota: T; usedPercent: number } | undefined;
  for (const quota of quotas) {
    const usedPercent = quotaUsedPercent(quota);
    if (usedPercent !== undefined && (!most || usedPercent > most.usedPercent)) most = { quota, usedPercent };
  }
  return most;
}

/** From this share used a window is drawn amber; used up, red. */
export const ALLOWANCE_WARNING_USED = 80;

export function allowanceTone(used: number | undefined): "unknown" | "neutral" | "warning" | "danger" {
  if (used === undefined) return "unknown";
  if (used >= 100) return "danger";
  return used >= ALLOWANCE_WARNING_USED ? "warning" : "neutral";
}

export function parseResetTime(resetsAt: string | undefined): number | undefined {
  if (resetsAt === undefined) return undefined;
  const text = resetsAt.trim();
  if (text === "") return undefined;
  const unix = text.match(UNIX_RESET);
  if (unix !== null) {
    const ms = Number(unix[1]) * 1000;
    if (!Number.isFinite(ms) || Number.isNaN(new Date(ms).getTime())) return undefined;
    return ms;
  }
  if (!ISO_RESET.test(text)) return undefined;
  const ms = Date.parse(text);
  return Number.isFinite(ms) ? ms : undefined;
}

/**
 * What words "in 3 hours": Intl.RelativeTimeFormat on the desktop; on the
 * phone its own words, as Hermes ships none (apps/mobile/src/ui/time.ts).
 */
export type RelativeWords = { format(value: number, unit: "minute" | "hour" | "day"): string };

/** When a window resets, as "in 3 hours" in the reader's language. */
export function resetIn(format: RelativeWords, at: number): string {
  const minutes = Math.round((at - Date.now()) / 60_000);
  if (Math.abs(minutes) < 60) return format.format(minutes, "minute");
  const hours = Math.round(minutes / 60);
  if (Math.abs(hours) < 48) return format.format(hours, "hour");
  return format.format(Math.round(hours / 24), "day");
}

/**
 * The account's windows the conversation's model draws on, alone: the person
 * found every pool of Antigravity's in the context card too much, with
 * Gemini 4's pool cut off below four rows (Usage shows them
 * all). The service names the model IDs a window covers where it knows them
 * (`models`), and the conversation's own ID decides;
 * a window it names none for is not guessed at. Where it says nothing (an
 * older service, no model menu), a window is "<window> · <pool>" or a
 * model's own reading named for it, and a pool names the model when each
 * word of one of its names ("Gemini 4 Models", "Claude and GPT models":
 * Claude, or GPT) is one of the model's, its effort in brackets left out --
 * the most specific name wins, as the service's own matching
 * (quota_summary.rs). With none covering or naming it, all.
 */
export function modelPool(quotas: readonly AgentQuotaWindow[], model: string | undefined): readonly AgentQuotaWindow[] {
  if (!model) return quotas;
  const covering = quotas.filter((quota) => quota.models?.includes(model));
  if (covering.length > 0) return covering;
  const unknown = quotas.filter((quota) => quota.models === undefined);
  const base = model.replace(/\s*\([^)]*\)\s*$/u, "");
  const words = (text: string) => text.toLowerCase().split(/[\s,()-]+/u).filter((word) => word && word !== "models" && word !== "model");
  const own = new Set(words(base));
  const score = (quota: AgentQuotaWindow) => {
    const pool = quota.label.includes(" · ") ? quota.label.slice(quota.label.indexOf(" · ") + 3) : quota.label;
    if (pool === base || pool === model) return Number.MAX_SAFE_INTEGER;
    const names = pool.split(/\s+and\s+|\s*&\s*|,\s*/iu).map(words).filter((name) => name.length > 0);
    return Math.max(0, ...names.filter((name) => name.every((word) => own.has(word))).map((name) => name.length));
  };
  const best = Math.max(0, ...unknown.map(score));
  return best > 0 ? unknown.filter((quota) => score(quota) === best) : quotas;
}
