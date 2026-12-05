import type { AgentKind } from "./generated/AgentKind";
import type { AgentUsageStats } from "./generated/AgentUsageStats";
import type { UsageCounts } from "./generated/UsageCounts";
import type { Locale } from "./i18n";

/** A day as `YYYY-MM-DD`, in the reader's time. */
export type Day = string;

const pad = (value: number) => String(value).padStart(2, "0");

export function localDay(date: Date): Day {
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

function utcDate(day: Day): Date {
  const [year, month, date] = day.split("-").map(Number);
  return new Date(Date.UTC(year, month - 1, date));
}

/** The day `count` days after `day`, or before when negative. */
export function addDays(day: Day, count: number): Day {
  const date = utcDate(day);
  date.setUTCDate(date.getUTCDate() + count);
  return date.toISOString().slice(0, 10);
}

/** An Agent the numbers can speak for: one that reported them. */
export function counted(stats: AgentUsageStats): boolean {
  return stats.unavailable === undefined;
}

/** Tokens per day across the Agents a view covers: every one, or one. */
export function dailyTokens(agents: readonly AgentUsageStats[], agent?: AgentKind): Map<Day, number> {
  const days = new Map<Day, number>();
  for (const stats of agents) {
    if (agent !== undefined && stats.agent !== agent) continue;
    for (const { date, tokens } of stats.days) {
      if (tokens > 0) days.set(date, (days.get(date) ?? 0) + tokens);
    }
  }
  return days;
}

export type UsageSummary = {
  tokens: number;
  activeDays: number;
  peak?: { date: Day; tokens: number };
  /** Days in a row up to today, or up to yesterday while today has none yet. */
  currentStreak: number;
  longestStreak: number;
};

export function summarize(agents: readonly AgentUsageStats[], days: ReadonlyMap<Day, number>, today: Day, agent?: AgentKind): UsageSummary {
  const tokens = agents
    .filter((stats) => counted(stats) && (agent === undefined || stats.agent === agent))
    .reduce((sum, stats) => sum + stats.totals.tokens, 0);
  let peak: UsageSummary["peak"];
  let longestStreak = 0;
  let run = 0;
  let previous: Day | undefined;
  for (const date of [...days.keys()].sort()) {
    const value = days.get(date) ?? 0;
    if (!peak || value > peak.tokens) peak = { date, tokens: value };
    run = previous !== undefined && addDays(previous, 1) === date ? run + 1 : 1;
    longestStreak = Math.max(longestStreak, run);
    previous = date;
  }
  let currentStreak = 0;
  let day = days.has(today) ? today : addDays(today, -1);
  while (days.has(day)) {
    currentStreak += 1;
    day = addDays(day, -1);
  }
  return { tokens, activeDays: days.size, peak, currentStreak, longestStreak };
}

export type HeatLevel = 0 | 1 | 2 | 3 | 4;
export type HeatCell = { date: Day; tokens: number; level: HeatLevel; future: boolean };
/** A column of seven days; `month` (0-11) when a month begins in it. */
export type HeatWeek = { cells: HeatCell[]; month?: number };

/** The weekday a week starts on, 0 for Sunday: Monday where the reader's
 *  calendar starts there. */
export function weekStart(locale: Locale): 0 | 1 {
  return locale === "zh-Hans" ? 1 : 0;
}

/**
 * `weeks` columns of days ending with today's, each cell shaded by its rank
 * among the shown days that had usage, in quarters: the busiest day is the
 * darkest, and one very large day does not leave every other one pale.
 */
export function heatmap(days: ReadonlyMap<Day, number>, today: Day, start: 0 | 1, weeks = 53): HeatWeek[] {
  const intoWeek = (utcDate(today).getUTCDay() - start + 7) % 7;
  const first = addDays(today, -intoWeek - (weeks - 1) * 7);
  const level = rankLevels([...days].filter(([date]) => date >= first && date <= today).map(([, tokens]) => tokens));
  const columns: HeatWeek[] = [];
  for (let week = 0; week < weeks; week += 1) {
    const cells: HeatCell[] = [];
    let month: number | undefined;
    for (let offset = 0; offset < 7; offset += 1) {
      const date = addDays(first, week * 7 + offset);
      const future = date > today;
      const tokens = future ? 0 : days.get(date) ?? 0;
      cells.push({ date, tokens, level: level(tokens), future });
      if (date.endsWith("-01") && !future) month = Number(date.slice(5, 7)) - 1;
    }
    columns.push({ cells, month });
  }
  return columns;
}

/**
 * Each value's shade by its rank among the shown values that had usage, in
 * quarters: the busiest is the darkest, and one very large value does not
 * leave every other one pale.
 */
export function rankLevels(values: readonly number[]): (tokens: number) => HeatLevel {
  const shown = values.filter((tokens) => tokens > 0).sort((a, b) => a - b);
  return (tokens) => {
    if (tokens <= 0) return 0;
    // How many shown values were at most this many tokens.
    let low = 0;
    let high = shown.length;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (shown[middle] <= tokens) low = middle + 1;
      else high = middle;
    }
    return Math.max(1, Math.ceil((4 * low) / shown.length)) as HeatLevel;
  };
}

/** The page's span: the last twelve months, a calendar month, or seven days. */
export type UsageRange = "year" | "month" | "week";

/** The first day of `day`'s month. */
export function monthOf(day: Day): Day {
  return `${day.slice(0, 7)}-01`;
}

/** The first day of the month `count` months after `month`'s. */
export function addMonths(month: Day, count: number): Day {
  const [year, number] = month.split("-").map(Number);
  return localDay(new Date(year, number - 1 + count, 1));
}

/** The days a month or a week covers: `anchor`'s calendar month, or the
 *  seven days ending with `anchor`. */
export function spanOf(range: Exclude<UsageRange, "year">, anchor: Day): { first: Day; last: Day } {
  if (range === "week") return { first: addDays(anchor, -6), last: anchor };
  const first = monthOf(anchor);
  return { first, last: addDays(addMonths(first, 1), -1) };
}

export type SpanSummary = { tokens: number; activeDays: number; peak?: { date: Day; tokens: number }; average: number };

/** A span's total, its days with usage, its busiest day and a day's mean
 *  over the days with usage. */
export function summarizeSpan(days: ReadonlyMap<Day, number>, first: Day, last: Day): SpanSummary {
  let tokens = 0;
  let activeDays = 0;
  let peak: SpanSummary["peak"];
  for (const [date, value] of days) {
    if (date < first || date > last || value <= 0) continue;
    tokens += value;
    activeDays += 1;
    if (!peak || value > peak.tokens || (value === peak.tokens && date < peak.date)) peak = { date, tokens: value };
  }
  return { tokens, activeDays, peak, average: activeDays ? Math.round(tokens / activeDays) : 0 };
}

export type MonthCell = { date: Day; tokens: number; level: HeatLevel; inMonth: boolean; future: boolean };

/** A month as calendar rows of seven from the reader's first weekday, each
 *  day shaded by its rank in the month. */
export function monthGrid(days: ReadonlyMap<Day, number>, month: Day, today: Day, start: 0 | 1): MonthCell[][] {
  const { first, last } = spanOf("month", month);
  const level = rankLevels([...days].filter(([date]) => date >= first && date <= last && date <= today).map(([, tokens]) => tokens));
  let day = addDays(first, -((utcDate(first).getUTCDay() - start + 7) % 7));
  const rows: MonthCell[][] = [];
  while (day <= last) {
    const row: MonthCell[] = [];
    for (let column = 0; column < 7; column += 1) {
      const inMonth = day >= first && day <= last;
      const future = day > today;
      const tokens = inMonth && !future ? days.get(day) ?? 0 : 0;
      row.push({ date: day, tokens, level: level(tokens), inMonth, future });
      day = addDays(day, 1);
    }
    rows.push(row);
  }
  return rows;
}

/** Tokens per hour of each day across the Agents a view covers. */
export function hourlyTokens(agents: readonly AgentUsageStats[], agent?: AgentKind): Map<Day, number[]> {
  const hours = new Map<Day, number[]>();
  for (const stats of agents) {
    if (!counted(stats) || (agent !== undefined && stats.agent !== agent)) continue;
    for (const { date, hour, tokens } of stats.hours ?? []) {
      if (tokens <= 0 || hour < 0 || hour > 23) continue;
      const day = hours.get(date) ?? Array.from({ length: 24 }, () => 0);
      day[hour] += tokens;
      hours.set(date, day);
    }
  }
  return hours;
}

export type HourCell = { date: Day; hour: number; tokens: number; level: HeatLevel };

/** Seven rows of the span's days, each of 24 hours, shaded by rank in the span. */
export function weekHours(hours: ReadonlyMap<Day, readonly number[]>, first: Day): HourCell[][] {
  const dates = Array.from({ length: 7 }, (_, index) => addDays(first, index));
  const level = rankLevels(dates.flatMap((date) => [...(hours.get(date) ?? [])]));
  return dates.map((date) => Array.from({ length: 24 }, (_, hour) => {
    const tokens = hours.get(date)?.[hour] ?? 0;
    return { date, hour, tokens, level: level(tokens) };
  }));
}

/** The hour of the day with the most tokens across the span, if any. */
export function busiestHour(hours: ReadonlyMap<Day, readonly number[]>, first: Day, last: Day): number | undefined {
  const sums = Array.from({ length: 24 }, () => 0);
  for (const [date, day] of hours) {
    if (date < first || date > last) continue;
    day.forEach((tokens, hour) => { sums[hour] += tokens; });
  }
  const most = Math.max(...sums);
  return most > 0 ? sums.indexOf(most) : undefined;
}

export type ModelRow = { agent: AgentKind; model: string; counts: UsageCounts };

/** Every model of the Agents a view covers over a span, largest first: each
 *  day's models added up, a part where every day reported it. */
export function spanModelRows(agents: readonly AgentUsageStats[], first: Day, last: Day, agent?: AgentKind): ModelRow[] {
  const rows = new Map<string, ModelRow>();
  const add = (sum: number | undefined, part: number | undefined) => sum === undefined || part === undefined ? undefined : sum + part;
  for (const stats of agents) {
    if (!counted(stats) || (agent !== undefined && stats.agent !== agent)) continue;
    for (const { date, model, counts } of stats.dayModels ?? []) {
      if (date < first || date > last) continue;
      const key = `${stats.agent}:${model}`;
      const row = rows.get(key);
      rows.set(key, row ? { ...row, counts: {
        tokens: row.counts.tokens + counts.tokens,
        input: add(row.counts.input, counts.input),
        cached: add(row.counts.cached, counts.cached),
        cacheWrites: add(row.counts.cacheWrites, counts.cacheWrites),
        output: add(row.counts.output, counts.output),
        reasoning: add(row.counts.reasoning, counts.reasoning),
      } } : { agent: stats.agent, model, counts: { ...counts } });
    }
  }
  return [...rows.values()].filter((row) => row.counts.tokens > 0)
    .sort((a, b) => b.counts.tokens - a.counts.tokens || a.model.localeCompare(b.model));
}

/**
 * How much of the input the cache supplied, over the Agents a view covers
 * whose numbers split it, for all their time or over a span (each day's
 * models then): `left` names those whose numbers do not -- Codex's account
 * gives only its total -- when they have tokens in the view.
 */
export function cacheShare(agents: readonly AgentUsageStats[], agent?: AgentKind, span?: { first: Day; last: Day }): { share: number; left: AgentKind[] } | undefined {
  let cached = 0;
  let tokens = 0;
  const left: AgentKind[] = [];
  for (const stats of agents) {
    if (!counted(stats) || (agent !== undefined && stats.agent !== agent)) continue;
    if (stats.totals.cached === undefined) {
      const used = span ? stats.days.some(({ date, tokens }) => date >= span.first && date <= span.last && tokens > 0) : stats.totals.tokens > 0;
      if (used) left.push(stats.agent);
      continue;
    }
    if (!span) {
      cached += stats.totals.cached;
      tokens += stats.totals.tokens;
      continue;
    }
    for (const { date, counts } of stats.dayModels ?? []) {
      if (date < span.first || date > span.last) continue;
      cached += counts.cached ?? 0;
      tokens += counts.tokens;
    }
  }
  return tokens > 0 ? { share: cached / tokens, left } : undefined;
}

/** How much of the input its models' records here took from the cache, for
 *  an Agent whose total does not split it (Codex's account). */
export function recordsCacheShare(stats: AgentUsageStats): number | undefined {
  if (stats.totals.cached !== undefined || stats.modelsFrom !== "records") return undefined;
  const cached = stats.models.reduce((sum, row) => sum + (row.counts.cached ?? 0), 0);
  const tokens = stats.models.reduce((sum, row) => sum + row.counts.tokens, 0);
  return tokens > 0 ? cached / tokens : undefined;
}

/** A share as the reader writes it, never rounded up to all: 98.6%. */
export function percent(locale: Locale, share: number): string {
  // A hair over, so that 0.986, stored as a little less, stays itself.
  return new Intl.NumberFormat(locale, { style: "percent", minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(Math.floor(share * 1000 + 1e-6) / 1000);
}

/** The conversations an Agent had over a span, where it knows them. */
export function spanSessions(stats: AgentUsageStats, first: Day, last: Day): number | undefined {
  if (stats.sessions === undefined) return undefined;
  const places = new Set<number>();
  for (const { date, sessions } of stats.sessionDays ?? []) {
    if (date >= first && date <= last) sessions.forEach((place) => places.add(place));
  }
  return places.size;
}

/** A length of time as hours and minutes, minutes and seconds, or seconds. */
export function durationParts(seconds: number): { value: number; unit: "hours" | "minutes" | "seconds" }[] {
  const whole = Math.max(0, Math.round(seconds));
  const hours = Math.floor(whole / 3600);
  const minutes = Math.floor((whole % 3600) / 60);
  if (hours > 0) return [{ value: hours, unit: "hours" }, ...(minutes > 0 ? [{ value: minutes, unit: "minutes" as const }] : [])];
  if (minutes > 0) return [{ value: minutes, unit: "minutes" }, ...(whole % 60 > 0 ? [{ value: whole % 60, unit: "seconds" as const }] : [])];
  return [{ value: whole, unit: "seconds" }];
}

/** Every model of the Agents a view covers, largest first. */
export function modelRows(agents: readonly AgentUsageStats[], agent?: AgentKind): ModelRow[] {
  return agents
    .filter((stats) => counted(stats) && (agent === undefined || stats.agent === agent))
    .flatMap((stats) => stats.models.map((row) => ({ agent: stats.agent, model: row.model, counts: row.counts })))
    .sort((a, b) => b.counts.tokens - a.counts.tokens || a.model.localeCompare(b.model));
}

/** Big counts as the reader's language shortens them: 1.35B, 13.5亿. */
export function compactTokens(locale: Locale, value: number): string {
  return new Intl.NumberFormat(locale, { notation: "compact", maximumSignificantDigits: 3 }).format(value);
}

export function fullTokens(locale: Locale, value: number): string {
  return new Intl.NumberFormat(locale).format(value);
}

export function longDay(locale: Locale, day: Day): string {
  return new Intl.DateTimeFormat(locale, { year: "numeric", month: "short", day: "numeric", weekday: "short", timeZone: "UTC" }).format(utcDate(day));
}

export function shortDay(locale: Locale, day: Day): string {
  return new Intl.DateTimeFormat(locale, { month: "short", day: "numeric", timeZone: "UTC" }).format(utcDate(day));
}

export function monthTitle(locale: Locale, month: Day): string {
  return new Intl.DateTimeFormat(locale, { year: "numeric", month: "long", timeZone: "UTC" }).format(utcDate(month));
}

export function monthLabel(locale: Locale, month: number): string {
  return new Intl.DateTimeFormat(locale, { month: "short", timeZone: "UTC" }).format(new Date(Date.UTC(2026, month, 1)));
}

/** Short weekday names, in column order from `start`. */
export function weekdayLabels(locale: Locale, start: 0 | 1): string[] {
  const format = new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" });
  // 2026-09-27 was a Sunday.
  return Array.from({ length: 7 }, (_, index) => format.format(new Date(Date.UTC(2026, 8, 27 + start + index))));
}
