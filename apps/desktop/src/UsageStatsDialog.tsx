import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { Icon } from "./Icon";
import { safetyCheckNotes } from "./safetyChecks";

import { AGENT_PRODUCT_NAMES, AgentAvatar } from "./AgentIdentity";
import type { AgentPresentationPreference } from "./desktopSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { AgentUsageStats } from "./generated/AgentUsageStats";
import type { ReadUsageStatsResponse } from "./generated/ReadUsageStatsResponse";
import type { ResetUsageStatsResponse } from "./generated/ResetUsageStatsResponse";
import type { UsageStatsResetMode } from "./generated/UsageStatsResetMode";
import type { Locale } from "./i18n";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd, usageHomes } from "./rpc";
import { serviceMessage } from "./serviceText";
import {
  addDays, addMonths, busiestHour, cacheShare, compactTokens, counted, dailyTokens, durationParts, fullTokens, heatmap, hourlyTokens, localDay,
  longDay, modelRows, monthGrid, monthLabel, monthOf, monthTitle, percent, recordsCacheShare, shortDay, spanModelRows, spanOf, spanSessions,
  summarize, summarizeSpan, weekdayLabels, weekHours, weekStart, type Day, type HeatCell, type HeatWeek, type UsageRange,
} from "./usageStats";

type Copy = ReturnType<typeof useUiText>["usageStats"];

/**
 * Tokens over time, per Agent: totals, a day-by-day grid of the last year and
 * the models behind them, as the Codex app and Claude Code show their own.
 * Read when the page opens and on Refresh, each Agent on its own and shown as
 * it comes. Codex's numbers are its account's, with its models from its
 * session records; the other Agents' come from their session records, and an
 * Agent without numbers says why instead of showing zero.
 */
export function UsageStatsDialog({ agents, connected, canReset = false, onClose, presentations = [], avatars = {} }: {
  /** The Agents the user keeps, in their order. */
  agents: AgentDescriptor[];
  connected: boolean;
  /** The service keeps a ledger it can reset (`usageStatsReset`). */
  canReset?: boolean;
  onClose: () => void;
  presentations?: AgentPresentationPreference[];
  avatars?: Partial<Record<AgentKind, string>>;
}) {
  const text = useUiText();
  const copy = text.usageStats;
  const locale = useLocale();
  const dialogRef = useModalBehavior(true, onClose);
  const [stats, setStats] = useState<AgentUsageStats[]>();
  // The Agents asked for and not answered yet.
  const [pending, setPending] = useState<AgentKind[]>([]);
  const reading = pending.length > 0;
  const round = useRef(0);
  const [failure, setFailure] = useState<string>();
  // The reset's choice, open under the header, then sent.
  const [resetting, setResetting] = useState<"open" | "running">();
  const [resetFailure, setResetFailure] = useState<string>();
  const [view, setView] = useState<AgentKind>();
  const [today, setToday] = useState(() => localDay(new Date()));
  // The year first; a month or seven days on request, earlier ones a step
  // at a time (as Claude's desktop app has it).
  const [range, setRange] = useState<UsageRange>("year");
  const [anchor, setAnchor] = useState<Day>();

  // Each Agent asked for on its own, so that one with years of records does
  // not hold the others back; a later reading's answers replace
  // an earlier one's as they come.
  const order = useMemo(() => agents.length > 0 ? agents.map((agent) => agent.id) : Object.keys(AGENT_PRODUCT_NAMES) as AgentKind[], [agents]);
  const asked = order.join(",");
  const read = useCallback(async () => {
    const turn = ++round.current;
    const each = asked.split(",") as AgentKind[];
    setPending(each);
    setFailure(undefined);
    // The Windows user's home too, on a Windows desktop: the Agents run
    // there outside Synchord keep their records under it.
    const otherHomes = await usageHomes();
    const params = { utcOffsetMinutes: -new Date().getTimezoneOffset(), ...(otherHomes.length > 0 ? { otherHomes } : {}) };
    await Promise.all(each.map(async (agent) => {
      try {
        const reply = await callAgentd<ReadUsageStatsResponse>("usage.stats", { ...params, agents: [agent] });
        if (round.current !== turn) return;
        setStats((before) => [...(before ?? []).filter((item) => !reply.agents.some((next) => next.agent === item.agent)), ...reply.agents]);
        setToday(localDay(new Date()));
      } catch (cause) {
        if (round.current === turn) setFailure(String(cause));
      } finally {
        if (round.current === turn) setPending((before) => before.filter((item) => item !== agent));
      }
    }));
  }, [asked]);
  const readOnOpen = useRef(false);
  useEffect(() => {
    if (!connected || readOnOpen.current) return;
    readOnOpen.current = true;
    void read();
  }, [connected, read]);

  const shown = useMemo(() => (stats ?? [])
    .filter((item) => order.includes(item.agent))
    .sort((a, b) => order.indexOf(a.agent) - order.indexOf(b.agent)), [order, stats]);
  const reported = useMemo(() => shown.filter(counted), [shown]);
  const selected = reported.find((item) => item.agent === view);
  // Still to come, in the user's order.
  const coming = order.filter((agent) => pending.includes(agent) && !shown.some((item) => item.agent === agent));
  const days = useMemo(() => dailyTokens(reported, selected?.agent), [reported, selected]);
  const start = weekStart(locale);
  const weeks = useMemo(() => heatmap(days, today, start), [days, today, start]);
  const summary = summarize(reported, days, today, selected?.agent);
  const span = range === "year" ? undefined : spanOf(range, anchor ?? (range === "month" ? monthOf(today) : today));
  const spanSummary = span && summarizeSpan(days, span.first, span.last);
  const hours = useMemo(() => hourlyTokens(reported, selected?.agent), [reported, selected]);
  const busiest = range === "week" && span ? busiestHour(hours, span.first, span.last) : undefined;
  const models = span ? spanModelRows(reported, span.first, span.last, selected?.agent) : modelRows(reported, selected?.agent);
  // Codex's account counts days; its hours, like its models, are its records here.
  const hoursFromRecords = reported.filter((item) => item.hoursFrom === "records" && (item.hours?.length ?? 0) > 0 && (!selected || item === selected));
  const spanTokens = (item: AgentUsageStats) => span ? item.days.reduce((sum, day) => day.date >= span.first && day.date <= span.last ? sum + day.tokens : sum, 0) : item.totals.tokens;
  const shownTokens = spanSummary ? spanSummary.tokens : summary.tokens;
  function choose(next: UsageRange) {
    setRange(next);
    setAnchor(undefined);
  }
  function step(direction: -1 | 1) {
    if (!span) return;
    setAnchor(range === "month" ? addMonths(span.first, direction) : addDays(span.last, 7 * direction));
  }
  const legend = <span className={`usage-heatmap-legend${range === "month" ? " is-month" : ""}`} aria-hidden="true">{copy.less}{[0, 1, 2, 3, 4].map((level) => <span className={`usage-cell level-${level}`} key={level} />)}{copy.more}</span>;
  // How much of the input the cache supplied, beside the total: most of what
  // an Agent reads is its conversation again, from the cache.
  const fromCache = cacheShare(reported, selected?.agent, span);
  const cacheLine = fromCache && <small>{copy.cacheShare(percent(locale, fromCache.share), fromCache.left.length > 0)}</small>;
  const recordsShare = selected && !span ? recordsCacheShare(selected) : undefined;
  const amount = (parts: { value: number; unit: string }[]) => parts.map(({ value, unit }, index) => <Fragment key={unit}>{index > 0 ? " " : ""}{value}<span className="usage-unit"> {unit}</span></Fragment>);
  // An account's total with models from this computer's records: they do not
  // add up to it, and the page says so.
  const partialModels = reported.filter((item) => item.modelsFrom === "records" && item.models.length > 0 && (!selected || item === selected));
  const name = (agent: AgentKind) => agents.find((item) => item.id === agent)?.name || AGENT_PRODUCT_NAMES[agent];
  const avatar = (agent: AgentKind, size: number) => <AgentAvatar agent={agent} bitmapSrc={avatars[agent]} label={name(agent)} presentation={presentations.find((entry) => entry.agent === agent)} size={size} />;
  const tokens = (value: number) => compactTokens(locale, value);
  const views: (AgentKind | undefined)[] = [undefined, ...reported.map((item) => item.agent)];
  // The tabs: those with numbers, and those still to come, not yet to be chosen.
  const tabs = order.filter((agent) => views.includes(agent) || coming.includes(agent));
  // A reset is of the Agent in view, or of every one counted from records;
  // Codex's numbers are its account's.
  const resetAgent = selected && selected.agent !== "codex" ? selected.agent : undefined;
  const resetScope = resetAgent ? name(resetAgent) : copy.resetAll;
  const when = (unixMs: number) => new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(new Date(unixMs));
  // What the ledger keeps of deleted conversations, and since when it counts.
  const ledgerLine = (items: readonly AgentUsageStats[]) => {
    const deleted = items.reduce((sum, item) => sum + (item.ledger?.deletedConversations ?? 0), 0);
    const from = items.filter((item) => item.ledger?.countingFromUnixMs !== undefined)
      .map((item) => items.length > 1 ? `${name(item.agent)} ${copy.ledgerFrom(when(item.ledger!.countingFromUnixMs!))}` : copy.ledgerFrom(when(item.ledger!.countingFromUnixMs!)));
    return [deleted > 0 ? copy.ledgerDeleted(deleted) : undefined, ...from].filter(Boolean).join(" · ");
  };
  const ledgerItems = selected ? [selected] : reported;
  const ledgerWarnings = ledgerItems.filter((item) => item.ledger?.warning).map((item) => `${ledgerItems.length > 1 ? `${name(item.agent)}: ` : ""}${serviceMessage(locale, item.ledger!.warning!)}`);

  async function reset(mode: UsageStatsResetMode) {
    if (!globalThis.confirm(mode === "clear_deleted" ? copy.resetDeletedConfirm(resetScope) : copy.resetFromNowConfirm(resetScope))) return;
    setResetting("running");
    setResetFailure(undefined);
    try {
      // The other side's home too, as a reading takes it, so the baseline holds both.
      const otherHomes = await usageHomes();
      await callAgentd<ResetUsageStatsResponse>("usageStats.reset", { mode, ...(resetAgent ? { agent: resetAgent } : {}), ...(otherHomes.length > 0 ? { otherHomes } : {}) });
      setResetting(undefined);
      void read();
    } catch (cause) {
      setResetting("open");
      setResetFailure(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause)));
    }
  }

  function moveView(event: KeyboardEvent<HTMLDivElement>) {
    const step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (!step) return;
    event.preventDefault();
    const next = views[(views.indexOf(selected?.agent) + step + views.length) % views.length];
    setView(next);
    event.currentTarget.querySelector<HTMLButtonElement>(`#usage-view-${next ?? "all"}`)?.focus();
  }

  return <div className="dialog-backdrop" onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
    <div className="agent-status-dialog usage-stats-dialog" role="dialog" aria-modal="true" aria-label={copy.title} ref={dialogRef} tabIndex={-1}>
      <header>
        <div><h2>{copy.title}</h2><p>{copy.description}</p></div>
        <div className="agent-status-actions">
          {canReset && <button aria-expanded={Boolean(resetting)} className="button secondary compact" disabled={!connected || resetting === "running"} onClick={() => { setResetFailure(undefined); setResetting((now) => now ? undefined : "open"); }} type="button">{copy.reset}</button>}
          <button className="button secondary compact" disabled={reading || !connected} onClick={() => void read()} type="button">{reading ? text.agentStatus.refreshing : text.agentStatus.refresh}</button>
          <button aria-label={text.agentStatus.close} className="dialog-close" onClick={onClose} title={text.agentStatus.close} type="button"><Icon name="close" size={14} /></button>
        </div>
      </header>
      {canReset && resetting && <section aria-label={copy.resetTitle(resetScope)} className="usage-reset">
        <h3>{copy.resetTitle(resetScope)}</h3>
        {!resetAgent && <p className="usage-stats-note">{copy.resetCodex}</p>}
        <div className="usage-reset-options">
          <div><button className="button secondary compact" disabled={resetting === "running"} onClick={() => void reset("clear_deleted")} type="button">{copy.resetDeleted}</button><small>{copy.resetDeletedHelp}</small></div>
          <div><button className="button secondary compact" disabled={resetting === "running"} onClick={() => void reset("from_now")} type="button">{copy.resetFromNow}</button><small>{copy.resetFromNowHelp}</small></div>
        </div>
        {resetFailure && <p className="usage-stats-status is-error" role="alert">{copy.resetFailed} {resetFailure}</p>}
        <div><button className="button ghost compact" disabled={resetting === "running"} onClick={() => setResetting(undefined)} type="button">{copy.resetCancel}</button></div>
      </section>}
      {tabs.length > 1 && <div className="extensions-agent-tabs usage-stats-tabs" role="tablist" aria-label={copy.byAgent} onKeyDown={moveView}>
        {[undefined, ...tabs].map((agent) => {
          const active = agent === selected?.agent;
          const waiting = agent !== undefined && coming.includes(agent);
          return <button aria-selected={active} className="extensions-agent-tab" disabled={waiting} id={`usage-view-${agent ?? "all"}`} key={agent ?? "all"} onClick={() => setView(agent)} role="tab" tabIndex={active ? 0 : -1} title={waiting ? copy.reading : undefined} type="button">
            {agent && avatar(agent, 20)}
            <span>{agent ? name(agent) : copy.all}</span>
          </button>;
        })}
      </div>}
      <div className="agent-status-body usage-stats-body">
        {!stats && !failure && <p className="usage-stats-status" role="status">{connected ? copy.reading : copy.offline}</p>}
        {failure && <p className="usage-stats-status is-error" role="alert">{copy.failed} {failure}</p>}
        {stats && coming.length > 0 && !selected && <p className="usage-stats-status" role="status">{copy.stillReading(coming.map(name).join(locale === "en" ? ", " : "、"))}</p>}
        {stats && <>
          {!spanSummary ? <dl className="usage-stats-tiles">
            <div><dt>{copy.total}</dt><dd title={fullTokens(locale, summary.tokens)}>{tokens(summary.tokens)}</dd>{cacheLine}</div>
            <div><dt>{copy.activeDays}</dt><dd>{summary.activeDays}</dd></div>
            <div><dt>{copy.peakDay}</dt><dd title={summary.peak && fullTokens(locale, summary.peak.tokens)}>{summary.peak ? tokens(summary.peak.tokens) : "—"}</dd>{summary.peak && <small>{longDay(locale, summary.peak.date)}</small>}</div>
            <div><dt>{copy.currentStreak}</dt><dd>{amount([{ value: summary.currentStreak, unit: copy.dayUnit(summary.currentStreak) }])}</dd></div>
            <div><dt>{copy.longestStreak}</dt><dd>{amount([{ value: summary.longestStreak, unit: copy.dayUnit(summary.longestStreak) }])}</dd></div>
            {selected?.longestTurnSeconds !== undefined && <div><dt>{copy.longestTurn}</dt><dd>{amount(durationParts(selected.longestTurnSeconds).map(({ value, unit }) => ({ value, unit: copy.units[unit] })))}</dd></div>}
          </dl> : <dl className="usage-stats-tiles">
            <div><dt>{copy.spanTotal}</dt><dd title={fullTokens(locale, spanSummary.tokens)}>{tokens(spanSummary.tokens)}</dd>{cacheLine}</div>
            <div><dt>{copy.activeDays}</dt><dd>{spanSummary.activeDays}</dd></div>
            <div><dt>{copy.peakDay}</dt><dd title={spanSummary.peak && fullTokens(locale, spanSummary.peak.tokens)}>{spanSummary.peak ? tokens(spanSummary.peak.tokens) : "—"}</dd>{spanSummary.peak && <small>{longDay(locale, spanSummary.peak.date)}</small>}</div>
            <div><dt>{copy.average}</dt><dd title={spanSummary.activeDays ? fullTokens(locale, spanSummary.average) : undefined}>{spanSummary.activeDays ? tokens(spanSummary.average) : "—"}</dd></div>
            {range === "week" && <div><dt>{copy.busiestHour}</dt><dd>{busiest === undefined ? "—" : copy.hourSpan(busiest)}</dd></div>}
          </dl>}
          {selected?.unreadable !== undefined && <p className="usage-stats-status is-warning" role="note">{copy.unreadable(selected.unreadable)}</p>}
          {ledgerLine(ledgerItems) && <p className="usage-stats-note usage-ledger-line">{ledgerLine(ledgerItems)}</p>}
          {ledgerWarnings.map((warning) => <p className="usage-stats-status is-warning" key={warning} role="note">{warning}</p>)}
          {selected && !span && <p className="usage-stats-split">{[
            copy.sources[selected.source],
            selected.sessions !== undefined ? copy.sessions(selected.sessions) : undefined,
            selected.totals.input !== undefined && selected.totals.output !== undefined
              ? ((selected.totals.cacheWrites ?? 0) > 0
                ? copy.splitWrites(tokens(selected.totals.input), tokens(selected.totals.cached ?? 0), tokens(selected.totals.cacheWrites ?? 0), tokens(selected.totals.output))
                : copy.split(tokens(selected.totals.input), tokens(selected.totals.cached ?? 0), tokens(selected.totals.output)))
                + (selected.totals.reasoning !== undefined ? copy.thinking(tokens(selected.totals.reasoning)) : "")
              : undefined,
            recordsShare !== undefined ? copy.recordsCacheShare(percent(locale, recordsShare)) : undefined,
          ].filter(Boolean).join(" · ")}</p>}
          <section className="usage-stats-section">
            <header className="usage-stats-section-head">
              <div className="usage-range-head">
                <h3>{!span ? copy.year : range === "month" ? monthTitle(locale, span.first) : copy.weekTitle(shortDay(locale, span.first), shortDay(locale, span.last))}</h3>
                <div aria-label={copy.range} className="usage-range" role="group">
                  {(["year", "month", "week"] as const).map((option) => <button aria-pressed={range === option} key={option} onClick={() => choose(option)} type="button">{copy.ranges[option]}</button>)}
                </div>
                {span && <span className="usage-range-nav">
                  <button aria-label={copy.earlier} onClick={() => step(-1)} title={copy.earlier} type="button">‹</button>
                  <button aria-label={copy.later} disabled={span.last >= today} onClick={() => step(1)} title={copy.later} type="button">›</button>
                </span>}
              </div>
              {range !== "week" && legend}
            </header>
            {!span && <YearGrid copy={copy} days={summary.activeDays} locale={locale} start={start} total={tokens([...days.values()].reduce((sum, value) => sum + value, 0))} weeks={weeks} />}
            {span && range === "month" && <MonthGrid copy={copy} days={days} locale={locale} month={span.first} start={start} today={today} />}
            {span && range === "week" && <>
              <WeekBars copy={copy} days={days} first={span.first} locale={locale} today={today} />
              <div className="usage-stats-section-head"><h4>{copy.byHour}</h4>{legend}</div>
              {busiest === undefined && spanSummary?.activeDays ? <p className="usage-stats-note">{copy.noHours}</p>
                : <HourGrid copy={copy} first={span.first} hours={hours} locale={locale} />}
              <p className="usage-stats-note">{copy.hoursNote}</p>
            </>}
            {(spanSummary ? spanSummary.activeDays : summary.activeDays) === 0 && <p className="usage-stats-note">{span ? copy.emptySpan : copy.empty}</p>}
            {range === "week" && hoursFromRecords.map((item) => <p className="usage-stats-note" key={item.agent}>{copy.hoursFromRecords(name(item.agent))}</p>)}
          </section>
          {!selected && <section className="usage-stats-section">
            <h3>{copy.byAgent}</h3>
            <ul className="usage-agent-list">{order.map((agent) => {
              const item = shown.find((each) => each.agent === agent);
              // One still being read, in its place.
              if (!item) return coming.includes(agent) && <li className="is-unavailable" key={agent}>
                {avatar(agent, 26)}
                <div className="usage-agent-copy"><strong>{name(agent)}</strong><small>{copy.reading}</small></div>
              </li>;
              const share = shownTokens > 0 && counted(item) ? spanTokens(item) / shownTokens : 0;
              // The conversations of the period shown.
              const sessions = span ? spanSessions(item, span.first, span.last) : item.sessions;
              return <li className={counted(item) ? "" : "is-unavailable"} key={item.agent}>
                {avatar(item.agent, 26)}
                <div className="usage-agent-copy">
                  <strong>{name(item.agent)}</strong>
                  <small>{item.unavailable ? copy.gaps[item.unavailable] : [copy.sources[item.source], sessions !== undefined ? copy.sessions(sessions) : undefined].filter(Boolean).join(" · ")}</small>
                  {item.unreadable !== undefined && <small className="usage-agent-warning">{copy.unreadable(item.unreadable)}</small>}
                </div>
                {counted(item) && <>
                  <span className="usage-agent-bar" aria-hidden="true"><span style={{ width: `${Math.max(share * 100, spanTokens(item) > 0 ? 1 : 0)}%` }} /></span>
                  <span className="usage-agent-tokens" title={fullTokens(locale, spanTokens(item))}>{tokens(spanTokens(item))}</span>
                </>}
              </li>;
            })}</ul>
          </section>}
          <section className="usage-stats-section">
            <h3>{copy.byModel}</h3>
            {models.length === 0
              ? <p className="usage-stats-note">{copy.noModels}</p>
              : <ModelTable copy={copy} locale={locale} models={models} withAgent={!selected} avatar={(agent) => avatar(agent, 16)} />}
            {partialModels.map((item) => <p className="usage-stats-note" key={item.agent}>{copy.modelsFromRecords(name(item.agent))}</p>)}
          </section>
          <p className="usage-stats-note">{copy.note}</p>
          {shown.filter((item) => !selected || item.agent === selected.agent).flatMap((item) => safetyCheckNotes(locale, item.notes).map((line) => <p className="usage-stats-note" key={`${item.agent}:${line}`}>{line}</p>))}
          {fromCache && fromCache.left.length > 0 && <p className="usage-stats-note">{copy.cacheLeftOut(fromCache.left.map(name).join(locale === "en" ? ", " : "、"))}</p>}
        </>}
      </div>
    </div>
  </div>;
}

/** A month as a calendar, each day with its tokens; hovering a day names it. */
function MonthGrid({ days, month, today, start, locale, copy }: {
  days: ReadonlyMap<Day, number>;
  month: Day;
  today: Day;
  start: 0 | 1;
  locale: Locale;
  copy: Copy;
}) {
  const rows = useMemo(() => monthGrid(days, month, today, start), [days, month, today, start]);
  return <div className="usage-month">
    {weekdayLabels(locale, start).map((label) => <span aria-hidden="true" className="usage-month-weekday" key={label}>{label}</span>)}
    {rows.flat().map((cell) => {
      const said = cell.tokens > 0 ? copy.cell(longDay(locale, cell.date), fullTokens(locale, cell.tokens)) : copy.cellEmpty(longDay(locale, cell.date));
      const shown = cell.inMonth && !cell.future;
      return <span aria-hidden={!shown || undefined} aria-label={shown ? said : undefined} className={`usage-cell usage-month-day level-${cell.level}${cell.inMonth ? "" : " is-outside"}${cell.future ? " is-later" : ""}`}
        key={cell.date} role={shown ? "img" : undefined} title={shown ? said : undefined}>
        <i>{Number(cell.date.slice(8))}</i>{cell.tokens > 0 && <em>{compactTokens(locale, cell.tokens)}</em>}
      </span>;
    })}
  </div>;
}

/** Seven days as bars, each with its tokens. */
function WeekBars({ days, first, today, locale, copy }: {
  days: ReadonlyMap<Day, number>;
  first: Day;
  today: Day;
  locale: Locale;
  copy: Copy;
}) {
  const dates = Array.from({ length: 7 }, (_, index) => addDays(first, index));
  const values = dates.map((date) => date > today ? 0 : days.get(date) ?? 0);
  const peak = Math.max(1, ...values);
  const named = new Intl.DateTimeFormat(locale, { weekday: "short", month: "numeric", day: "numeric", timeZone: "UTC" });
  return <div className="usage-week-bars">
    {dates.map((date, index) => {
      const value = values[index];
      const said = value > 0 ? copy.cell(longDay(locale, date), fullTokens(locale, value)) : copy.cellEmpty(longDay(locale, date));
      return <div aria-label={said} className="usage-week-day" key={date} role="img" title={said}>
        <strong aria-hidden="true">{value > 0 ? compactTokens(locale, value) : "—"}</strong>
        <span aria-hidden="true" className={`usage-week-bar${value > 0 ? "" : " is-empty"}`} style={value > 0 ? { height: `${Math.max(4, Math.round((120 * value) / peak))}px` } : undefined} />
        <small aria-hidden="true">{named.format(new Date(`${date}T00:00:00Z`))}</small>
      </div>;
    })}
  </div>;
}

/** Seven days of 24 hours each: when in the day the tokens went. */
function HourGrid({ hours, first, locale, copy }: {
  hours: ReadonlyMap<Day, readonly number[]>;
  first: Day;
  locale: Locale;
  copy: Copy;
}) {
  const rows = useMemo(() => weekHours(hours, first), [hours, first]);
  const weekday = new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" });
  return <div className="usage-hours">
    <span aria-hidden="true" />
    {Array.from({ length: 24 }, (_, hour) => <span aria-hidden="true" className="usage-hours-label" key={`h${hour}`}>{hour % 3 === 0 ? hour : ""}</span>)}
    {rows.flatMap((row) => [
      <span aria-hidden="true" className="usage-hours-day" key={`d${row[0].date}`}>{weekday.format(new Date(`${row[0].date}T00:00:00Z`))}</span>,
      ...row.map((cell) => {
        const said = copy.hourCell(longDay(locale, cell.date), cell.hour, cell.tokens > 0 ? fullTokens(locale, cell.tokens) : undefined);
        return <span aria-label={said} className={`usage-cell level-${cell.level}`} key={`${cell.date}:${cell.hour}`} role="img" title={said} />;
      }),
    ])}
  </div>;
}

/** The year, one square a day, in columns of weeks; hovering a day names it. */
function YearGrid({ weeks, locale, start, copy, total, days }: {
  weeks: HeatWeek[];
  locale: Locale;
  start: 0 | 1;
  copy: Copy;
  total: string;
  days: number;
}) {
  const [tip, setTip] = useState<{ cell: HeatCell; left: number; top: number; edge: "" | "start" | "end" }>();
  // The day the keys are on. The grid is one stop in the tab order; the
  // arrows move a day (up, down) or a week (left, right), and the day is read
  // out and shown as the pointer would show it.
  const [active, setActive] = useState<string>();
  const gridRef = useRef<HTMLDivElement>(null);
  const labels = weekdayLabels(locale, start);
  const cells = useMemo(() => weeks.flatMap((week) => week.cells).filter((cell) => !cell.future), [weeks]);
  const label = (cell: HeatCell) => cell.tokens > 0 ? copy.cell(longDay(locale, cell.date), fullTokens(locale, cell.tokens)) : copy.cellEmpty(longDay(locale, cell.date));
  function show(element: Element | null | undefined, cell: HeatCell) {
    const box = element?.closest(".usage-heatmap")?.getBoundingClientRect();
    const square = element?.getBoundingClientRect();
    if (!box || !square) return;
    const left = square.left - box.left + square.width / 2;
    setTip({ cell, left, top: square.top - box.top, edge: left < 90 ? "start" : box.width - left < 90 ? "end" : "" });
  }
  function focusDay(cell: HeatCell | undefined) {
    if (!cell) return;
    setActive(cell.date);
    show(gridRef.current?.querySelector(`[data-date="${cell.date}"]`), cell);
  }
  function move(event: KeyboardEvent<HTMLDivElement>) {
    const at = cells.findIndex((cell) => cell.date === active);
    const step = { ArrowUp: -1, ArrowDown: 1, ArrowLeft: -7, ArrowRight: 7 }[event.key];
    const next = step !== undefined ? cells[Math.min(cells.length - 1, Math.max(0, (at < 0 ? cells.length - 1 : at) + step))]
      : event.key === "Home" ? cells[0] : event.key === "End" ? cells.at(-1) : undefined;
    if (!next) return;
    event.preventDefault();
    focusDay(next);
  }
  // One grid for the months, the weekdays and the days, so a label always
  // lines up with its squares.
  return <div className="usage-heatmap" onMouseLeave={() => { if (document.activeElement !== gridRef.current) setTip(undefined); }}>
    <div aria-activedescendant={active ? `usage-day-${active}` : undefined} aria-label={copy.grid(total, days)} className="usage-heatmap-grid" onBlur={() => setTip(undefined)}
      onFocus={() => focusDay(cells.find((cell) => cell.date === active) ?? cells.at(-1))} onKeyDown={move} ref={gridRef} role="listbox" tabIndex={0}>
      {weeks.map((week, column) => week.month !== undefined && column < weeks.length - 2 && <span aria-hidden="true" className="usage-heatmap-month" key={`m${column}`} style={{ gridColumn: column + 2, gridRow: 1 }}>{monthLabel(locale, week.month)}</span>)}
      {labels.map((label, row) => [1, 3, 5].includes((start + row) % 7) && <span aria-hidden="true" className="usage-heatmap-weekday" key={`d${row}`} style={{ gridColumn: 1, gridRow: row + 2 }}>{label}</span>)}
      {weeks.flatMap((week, column) => week.cells.map((cell, row) => cell.future
        ? <span aria-hidden="true" className={`usage-cell level-${cell.level} is-future`} data-date={cell.date} key={cell.date} style={{ gridColumn: column + 2, gridRow: row + 2 }} />
        : <span aria-label={label(cell)} aria-selected={active === cell.date} className={`usage-cell level-${cell.level}${active === cell.date ? " is-active" : ""}`} data-date={cell.date} id={`usage-day-${cell.date}`} key={cell.date}
          onMouseEnter={(event) => show(event.currentTarget, cell)} role="option" style={{ gridColumn: column + 2, gridRow: row + 2 }} />))}
    </div>
    {tip && <div className={`usage-heatmap-tip ${tip.edge}`} role="tooltip" style={{ left: tip.left, top: tip.top }}>
      {label(tip.cell)}
    </div>}
  </div>;
}

function ModelTable({ models, withAgent, avatar, copy, locale }: {
  models: ReturnType<typeof modelRows>;
  withAgent: boolean;
  avatar: (agent: AgentKind) => ReactNode;
  copy: Copy;
  locale: Locale;
}) {
  const tokens = (value?: number) => value === undefined ? "—" : compactTokens(locale, value);
  const thinking = models.some((row) => row.counts.reasoning !== undefined);
  const writes = models.some((row) => (row.counts.cacheWrites ?? 0) > 0);
  return <div className="usage-model-table">
    <table>
      <thead><tr>
        <th scope="col">{copy.model}</th>
        <th scope="col">{copy.tokens}</th>
        <th scope="col">{copy.input}</th>
        <th scope="col">{copy.cached}</th>
        {writes && <th scope="col">{copy.cacheWrites}</th>}
        <th scope="col">{copy.output}</th>
        {thinking && <th scope="col">{copy.reasoning}</th>}
      </tr></thead>
      <tbody>{models.map((row) => <tr key={`${row.agent}:${row.model}`}>
        <th scope="row"><span className="usage-model-name">{withAgent && avatar(row.agent)}<span>{row.model}</span></span></th>
        <td title={fullTokens(locale, row.counts.tokens)}>{tokens(row.counts.tokens)}</td>
        <td>{tokens(row.counts.input)}</td>
        <td>{tokens(row.counts.cached)}</td>
        {writes && <td>{tokens(row.counts.cacheWrites)}</td>}
        <td>{tokens(row.counts.output)}</td>
        {thinking && <td>{tokens(row.counts.reasoning)}</td>}
      </tr>)}</tbody>
    </table>
  </div>;
}
