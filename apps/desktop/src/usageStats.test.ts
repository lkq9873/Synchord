import { describe, expect, it } from "vitest";

import type { AgentUsageStats } from "./generated/AgentUsageStats";
import {
  addDays, addMonths, busiestHour, cacheShare, compactTokens, dailyTokens, durationParts, heatmap, hourlyTokens, modelRows, monthGrid, percent,
  recordsCacheShare, spanModelRows, spanOf, spanSessions, summarize, summarizeSpan, weekdayLabels, weekHours,
} from "./usageStats";

const claude: AgentUsageStats = {
  agent: "claude", source: "records", sessions: 3,
  days: [{ date: "2026-09-27", tokens: 100 }, { date: "2026-09-28", tokens: 300 }, { date: "2026-09-30", tokens: 50 }],
  totals: { tokens: 450, input: 400, cached: 300, output: 50 },
  models: [{ model: "claude-haiku-4-5", counts: { tokens: 450, input: 400, cached: 300, output: 50 } }],
};
const codex: AgentUsageStats = {
  agent: "codex", source: "account",
  days: [{ date: "2026-09-01", tokens: 1000 }, { date: "2026-09-29", tokens: 200 }, { date: "2026-09-30", tokens: 25 }],
  // Its account's lifetime reaches further back than the days it lists.
  totals: { tokens: 5000 }, models: [],
};
// Signed in with an API key: its account reports nothing.
const muse: AgentUsageStats = { agent: "muse", source: "account", unavailable: "not_reported", days: [], totals: { tokens: 0 }, models: [] };

describe("usage statistics", () => {
  it("adds the Agents' days together, or keeps one Agent's", () => {
    const all = dailyTokens([claude, codex, muse]);
    expect(all.get("2026-09-30")).toBe(75);
    expect(all.size).toBe(5);
    expect([...dailyTokens([claude, codex], "codex").keys()]).toEqual(["2026-09-01", "2026-09-29", "2026-09-30"]);
  });

  it("totals what the Agents report, with the busiest day and streaks", () => {
    const agents = [claude, codex, muse];
    const summary = summarize(agents, dailyTokens(agents), "2026-09-30");
    expect(summary).toEqual({ tokens: 5450, activeDays: 5, peak: { date: "2026-09-01", tokens: 1000 }, currentStreak: 4, longestStreak: 4 });
    // A streak still counts while today has no usage yet, and ends a day later.
    const days = dailyTokens([claude]);
    expect(summarize([claude], days, "2026-10-01").currentStreak).toBe(1);
    expect(summarize([claude], days, "2026-10-02").currentStreak).toBe(0);
    expect(summarize([claude], days, "2026-10-02").longestStreak).toBe(2);
  });

  it("lays a year out in weeks ending today, starting on the reader's first weekday", () => {
    // 2026-09-30 is a Wednesday.
    const weeks = heatmap(dailyTokens([claude, codex]), "2026-09-30", 1);
    expect(weeks).toHaveLength(53);
    expect(weeks.every((week) => week.cells.length === 7)).toBe(true);
    expect(weeks[0].cells[0].date).toBe("2025-09-29");
    const last = weeks[52].cells;
    expect(last.map((cell) => cell.date)).toEqual(["2026-09-28", "2026-09-29", "2026-09-30", "2026-10-01", "2026-10-02", "2026-10-03", "2026-10-04"]);
    expect(last.map((cell) => cell.future)).toEqual([false, false, false, true, true, true, true]);
    expect(heatmap(new Map(), "2026-09-30", 0)[52].cells[0].date).toBe("2026-09-27");
    // September begins in the week of 2026-08-31.
    expect(weeks.find((week) => week.cells.some((cell) => cell.date === "2026-09-01"))?.month).toBe(8);
  });

  it("shades by rank among the days with usage, so one large day leaves the rest visible", () => {
    const days = new Map([["2026-09-01", 10], ["2026-09-02", 20], ["2026-09-03", 30], ["2026-09-04", 40], ["2026-09-05", 1_000_000]]);
    const cells = heatmap(days, "2026-09-30", 0).flatMap((week) => week.cells);
    const level = (date: string) => cells.find((cell) => cell.date === date)?.level;
    expect(["2026-09-01", "2026-09-02", "2026-09-03", "2026-09-04", "2026-09-05", "2026-09-06"].map(level)).toEqual([1, 2, 3, 4, 4, 0]);
    // A single day of usage is the busiest one.
    expect(heatmap(new Map([["2026-09-29", 7]]), "2026-09-30", 0)[52].cells[2].level).toBe(4);
  });

  it("lists every model, largest first, with its Agent", () => {
    const grok: AgentUsageStats = { ...claude, agent: "grok", models: [{ model: "grok-4.6", counts: { tokens: 900 } }, { model: "grok-code", counts: { tokens: 20 } }] };
    expect(modelRows([claude, grok, codex]).map((row) => `${row.agent}:${row.model}`)).toEqual(["grok:grok-4.6", "claude:claude-haiku-4-5", "grok:grok-code"]);
    expect(modelRows([claude, grok], "claude")).toHaveLength(1);
  });

  it("shortens big counts the reader's way and names weekdays in column order", () => {
    expect(compactTokens("en", 1_352_548_376)).toBe("1.35B");
    expect(compactTokens("zh-Hans", 1_352_548_376)).toBe("13.5亿");
    expect(weekdayLabels("en", 0)[1]).toBe("Mon");
    expect(weekdayLabels("zh-Hans", 1)[0]).toBe("周一");
    expect(addDays("2026-02-28", 1)).toBe("2026-03-01");
  });
});

describe("a month or a week of the page", () => {
  it("covers a calendar month, or the seven days ending with a day", () => {
    expect(spanOf("month", "2026-02-14")).toEqual({ first: "2026-02-01", last: "2026-02-28" });
    expect(spanOf("month", "2026-12-31")).toEqual({ first: "2026-12-01", last: "2026-12-31" });
    expect(addMonths("2026-12-01", 1)).toBe("2027-01-01");
    expect(addMonths("2026-01-01", -1)).toBe("2025-12-01");
    expect(spanOf("week", "2026-10-13")).toEqual({ first: "2026-10-07", last: "2026-10-13" });
  });

  it("sums a span, its busiest day and a mean over the days with usage", () => {
    const days = new Map([["2026-09-27", 100], ["2026-09-28", 300], ["2026-09-30", 50], ["2026-10-01", 7]]);
    expect(summarizeSpan(days, "2026-09-01", "2026-09-30")).toEqual({ tokens: 450, activeDays: 3, peak: { date: "2026-09-28", tokens: 300 }, average: 150 });
    expect(summarizeSpan(days, "2026-08-01", "2026-08-31")).toEqual({ tokens: 0, activeDays: 0, peak: undefined, average: 0 });
  });

  it("lays a month out in weeks from the reader's first weekday", () => {
    // October 2026 begins on a Thursday.
    const rows = monthGrid(new Map([["2026-10-09", 6], ["2026-10-02", 2]]), "2026-10-01", "2026-10-13", 1);
    expect(rows[0].map((cell) => cell.date)).toEqual(["2026-09-28", "2026-09-29", "2026-09-30", "2026-10-01", "2026-10-02", "2026-10-03", "2026-10-04"]);
    expect(rows[0][0].inMonth).toBe(false);
    expect(rows.flat().find((cell) => cell.date === "2026-10-09")?.level).toBe(4);
    expect(rows.flat().find((cell) => cell.date === "2026-10-20")?.future).toBe(true);
    expect(rows.at(-1)?.at(-1)?.date).toBe("2026-11-01");
  });

  it("adds hours across Agents and finds the busiest hour of a week", () => {
    const hourly = hourlyTokens([
      { ...claude, hours: [{ date: "2026-10-12", hour: 9, tokens: 5 }, { date: "2026-10-13", hour: 15, tokens: 4 }] },
      { ...codex, hours: [{ date: "2026-10-13", hour: 15, tokens: 3 }], hoursFrom: "records" },
    ]);
    expect(hourly.get("2026-10-13")?.[15]).toBe(7);
    expect(busiestHour(hourly, "2026-10-07", "2026-10-13")).toBe(15);
    expect(busiestHour(hourly, "2026-09-01", "2026-09-07")).toBeUndefined();
    const rows = weekHours(hourly, "2026-10-07");
    expect(rows).toHaveLength(7);
    expect(rows[6][15]).toMatchObject({ date: "2026-10-13", hour: 15, tokens: 7, level: 4 });
  });

  it("adds a span's models from each day's, a part only where every day had it", () => {
    const rows = spanModelRows([{ ...claude, dayModels: [
      { date: "2026-09-27", model: "claude-haiku-4-5", counts: { tokens: 100, input: 90, cached: 50, output: 10 } },
      { date: "2026-09-28", model: "claude-haiku-4-5", counts: { tokens: 300 } },
      { date: "2026-10-01", model: "claude-opus-5-5", counts: { tokens: 7, input: 6, cached: 0, output: 1 } },
    ] }], "2026-09-01", "2026-09-30");
    expect(rows).toEqual([{ agent: "claude", model: "claude-haiku-4-5", counts: { tokens: 400, input: undefined, cached: undefined, output: undefined, reasoning: undefined } }]);
  });
  it("says how much of the input the cache supplied, leaving out an account's total it cannot split", () => {
    // Claude: 300 of 450 from the cache; Codex's account: no split.
    expect(cacheShare([claude, codex, muse])).toEqual({ share: 300 / 450, left: ["codex"] });
    expect(cacheShare([claude, codex], "claude")).toEqual({ share: 300 / 450, left: [] });
    expect(cacheShare([codex], "codex")).toBeUndefined();
    // Over a span: the days' models, and Codex left out only with tokens in it.
    const days = { ...claude, dayModels: [
      { date: "2026-09-27", model: "claude-haiku-4-5", counts: { tokens: 100, input: 90, cached: 80, output: 10 } },
      { date: "2026-09-28", model: "claude-haiku-4-5", counts: { tokens: 300, input: 280, cached: 200, output: 20 } },
    ] };
    expect(cacheShare([days, codex], undefined, { first: "2026-09-27", last: "2026-09-27" })).toEqual({ share: 0.8, left: [] });
    expect(cacheShare([days, codex], undefined, { first: "2026-09-27", last: "2026-09-29" })?.left).toEqual(["codex"]);
    // Codex's records here split what its account does not.
    expect(recordsCacheShare({ ...codex, modelsFrom: "records", models: [{ model: "gpt-6-astra", counts: { tokens: 200, cached: 150 } }] })).toBe(0.75);
    expect(recordsCacheShare(claude)).toBeUndefined();
    // Never rounded up to all of it.
    expect(percent("en", 0.9996)).toBe("99.9%");
    expect(percent("zh-Hans", 0.986)).toBe("98.6%");
  });

  it("counts a period's conversations once each, however many of its days they had", () => {
    const sessions = { ...claude, sessions: 3, sessionDays: [
      { date: "2026-09-27", sessions: [0, 1] }, { date: "2026-09-28", sessions: [1] }, { date: "2026-09-30", sessions: [2] },
    ] };
    expect(spanSessions(sessions, "2026-09-27", "2026-09-28")).toBe(2);
    expect(spanSessions(sessions, "2026-09-28", "2026-09-30")).toBe(2);
    expect(spanSessions(sessions, "2026-10-01", "2026-10-31")).toBe(0);
    expect(spanSessions(codex, "2026-09-01", "2026-09-30")).toBeUndefined();
  });

  it("says a length of time in its two largest units", () => {
    expect(durationParts(12_366)).toEqual([{ value: 3, unit: "hours" }, { value: 26, unit: "minutes" }]);
    expect(durationParts(7_200)).toEqual([{ value: 2, unit: "hours" }]);
    expect(durationParts(125)).toEqual([{ value: 2, unit: "minutes" }, { value: 5, unit: "seconds" }]);
    expect(durationParts(42)).toEqual([{ value: 42, unit: "seconds" }]);
  });
});
