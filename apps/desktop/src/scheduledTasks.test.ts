import { describe, expect, it } from "vitest";

import { uiTextFor } from "./i18n";
import { orderedTasks, recurrenceSummary } from "./scheduledTasks";
import { zonedInstant, zonedParts } from "./ScheduledTaskEditor";
import type { ScheduledTask } from "./generated/ScheduledTask";

// A task's time as the person reads it, and a wall-clock time in an
// explicit zone as the instant the service is sent.
describe("scheduled tasks' times", () => {
  it("says when a task runs", () => {
    const text = uiTextFor("en").scheduled;
    expect(recurrenceSummary(text, "en", { type: "daily", hour: 9, minute: 5 }, "Asia/Tokyo")).toBe("Daily at 09:05");
    expect(recurrenceSummary(text, "en", { type: "interval", anchor_unix_ms: 0, every_seconds: 1_800 }, "UTC")).toBe("Every 30 minutes");
    expect(recurrenceSummary(text, "en", { type: "interval", anchor_unix_ms: 0, every_seconds: 7_200 }, "UTC")).toBe("Every 2 hours");
    expect(recurrenceSummary(text, "en", { type: "weekly", weekdays: [3, 1], hour: 18, minute: 30 }, "UTC")).toBe("Mon, Wed at 18:30");
  });

  it("turns a date and time in a zone into its instant and back, across a change of offset", () => {
    const tokyo = zonedInstant("2026-10-18", "09:00", "Asia/Tokyo");
    expect(tokyo).toBe(Date.UTC(2026, 9, 18, 0, 0));
    expect(zonedParts(tokyo!, "Asia/Tokyo")).toEqual({ date: "2026-10-18", time: "09:00" });
    // New York leaves summer time on 2026-11-01: an hour later in UTC after it.
    expect(zonedInstant("2026-10-31", "09:00", "America/New_York")).toBe(Date.UTC(2026, 9, 31, 13, 0));
    expect(zonedInstant("2026-11-02", "09:00", "America/New_York")).toBe(Date.UTC(2026, 10, 2, 14, 0));
    expect(zonedInstant("not-a-date", "09:00", "UTC")).toBeUndefined();
  });

  it("lists running and next first, paused last", () => {
    const task = (id: string, next: number | null, paused = false) => ({ id, paused, nextRunAtUnixMs: next, definition: { name: id } } as unknown as ScheduledTask);
    expect(orderedTasks([task("paused", null, true), task("later", 200), task("soon", 100)]).map((each) => each.id)).toEqual(["soon", "later", "paused"]);
  });
});
