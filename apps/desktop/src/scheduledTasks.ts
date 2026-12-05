import { useCallback, useEffect, useRef, useState } from "react";

import type { ListScheduledTasksResponse } from "./generated/ListScheduledTasksResponse";
import type { ScheduledRecurrence } from "./generated/ScheduledRecurrence";
import type { ScheduledRun } from "./generated/ScheduledRun";
import type { ScheduledTask } from "./generated/ScheduledTask";
import type { ScheduledTaskResponse } from "./generated/ScheduledTaskResponse";
import type { UiText } from "./i18n";
import type { Locale } from "./i18n";
import { callAgentd, listenAgentdNotifications } from "./rpc";

/**
 * The scheduler's tasks and their active runs:
 * read once, then again on each `schedule.changed` invalidation and each
 * `schedule.attention`, newest answer winning.
 */
export function useScheduledTasks(connected: boolean) {
  const [listing, setListing] = useState<ListScheduledTasksResponse>();
  const [failure, setFailure] = useState<string>();
  const generation = useRef(0);
  const refresh = useCallback(async () => {
    const current = ++generation.current;
    try {
      const response = await callAgentd<ListScheduledTasksResponse>("schedule.list", { sessionId: null, includeDeleted: false });
      if (generation.current === current) { setListing(response); setFailure(undefined); }
    } catch (cause) {
      if (generation.current === current) setFailure(cause instanceof Error ? cause.message : String(cause));
    }
  }, []);
  useEffect(() => {
    if (!connected) return;
    void refresh();
    let live = true;
    let stop: (() => void) | undefined;
    void listenAgentdNotifications((event) => {
      if (event.method === "schedule.changed" || event.method === "schedule.attention") void refresh();
    }).then((unlisten) => { if (live) stop = unlisten; else unlisten(); }, () => undefined);
    return () => { live = false; stop?.(); };
  }, [connected, refresh]);
  return { listing, failure, refresh };
}

const taskNames = new Map<string, string>();

/**
 * The name of the task a scheduled turn came from, read once when such a turn
 * is drawn (`schedule.get`) and kept for the next; nothing is read otherwise.
 */
export function useScheduledTaskName(taskId: string): string | undefined {
  const [name, setName] = useState(() => taskNames.get(taskId));
  useEffect(() => {
    if (taskNames.has(taskId)) { setName(taskNames.get(taskId)); return; }
    let live = true;
    callAgentd<ScheduledTaskResponse>("schedule.get", { taskId }).then((response) => {
      taskNames.set(taskId, response.task.definition.name);
      if (live) setName(response.task.definition.name);
    }, () => undefined);
    return () => { live = false; };
  }, [taskId]);
  return name;
}

/** A fresh identity for an intention, kept across a transport retry. */
export function requestId(): string {
  return globalThis.crypto?.randomUUID?.() ?? `${Date.now().toString(16)}-${Math.random().toString(16).slice(2)}`;
}

/** Statuses a run is still in; `restoring` counts, as the contract says. */
export const ACTIVE_RUN: ReadonlySet<ScheduledRun["status"]> = new Set(["starting", "running", "restoring"]);

export function activeRun(listing: ListScheduledTasksResponse | undefined, taskId: string): ScheduledRun | undefined {
  return listing?.activeRuns.find((run) => run.taskId === taskId && ACTIVE_RUN.has(run.status));
}

const clock = (locale: Locale, hour: number, minute: number) =>
  new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit", hour12: false }).format(new Date(2000, 0, 1, hour, minute));

/** When a task runs, in the reader's words: "每天 09:00", "周一、周三 18:30". */
export function recurrenceSummary(text: UiText["scheduled"], locale: Locale, recurrence: ScheduledRecurrence, timeZone: string): string {
  switch (recurrence.type) {
    case "once":
      return text.once_(moment(locale, recurrence.at_unix_ms, Date.now(), timeZone));
    case "interval": {
      const seconds = recurrence.every_seconds;
      const [count, unit] = seconds % 86_400 === 0 ? [seconds / 86_400, text.unit.days]
        : seconds % 3_600 === 0 ? [seconds / 3_600, text.unit.hours] : [Math.round(seconds / 60), text.unit.minutes];
      return text.every_(count, unit);
    }
    case "daily":
      return text.daily_(clock(locale, recurrence.hour, recurrence.minute));
    case "weekly": {
      const days = [...recurrence.weekdays].sort((a, b) => a - b).map((day) => text.weekdays[day - 1] ?? String(day));
      return text.weekly_(new Intl.ListFormat(locale, { type: "conjunction", style: "narrow" }).format(days), clock(locale, recurrence.hour, recurrence.minute));
    }
  }
}

/** An instant as near as the reader needs it, in the task's own time zone. */
export function moment(locale: Locale, atMs: number, nowMs: number, timeZone?: string): string {
  const zone = timeZone || undefined;
  const day = (ms: number) => new Intl.DateTimeFormat("en-CA", { timeZone: zone, year: "numeric", month: "2-digit", day: "2-digit" }).format(ms);
  const time = new Intl.DateTimeFormat(locale, { timeZone: zone, hour: "2-digit", minute: "2-digit", hour12: false }).format(atMs);
  const today = day(nowMs), then = day(atMs), tomorrow = day(nowMs + 86_400_000), yesterday = day(nowMs - 86_400_000);
  const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  if (then === today) return `${relative.format(0, "day")} ${time}`;
  if (then === tomorrow) return `${relative.format(1, "day")} ${time}`;
  if (then === yesterday) return `${relative.format(-1, "day")} ${time}`;
  return `${new Intl.DateTimeFormat(locale, { timeZone: zone, month: "short", day: "numeric" }).format(atMs)} ${time}`;
}

/** The time zone the person's computer is in, the editor's default. */
export function localTimeZone(): string {
  try { return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"; } catch { return "UTC"; }
}

/** The zones offered: the person's, the task's, and the common ones; Intl's whole list when it has one. */
export function timeZones(current: string): string[] {
  const listed = (Intl as unknown as { supportedValuesOf?: (key: string) => string[] }).supportedValuesOf?.("timeZone") ?? [];
  const common = ["Asia/Tokyo", "Asia/Shanghai", "UTC", "Europe/London", "America/New_York", "America/Los_Angeles"];
  return [...new Set([current, localTimeZone(), ...common, ...listed])];
}

/** Tasks by their next run, paused ones last. */
export function orderedTasks(tasks: readonly ScheduledTask[]): ScheduledTask[] {
  return [...tasks].sort((a, b) => Number(a.paused) - Number(b.paused)
    || (a.nextRunAtUnixMs ?? Number.MAX_SAFE_INTEGER) - (b.nextRunAtUnixMs ?? Number.MAX_SAFE_INTEGER)
    || a.definition.name.localeCompare(b.definition.name));
}
