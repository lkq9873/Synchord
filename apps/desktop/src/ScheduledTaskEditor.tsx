import { useMemo, useState } from "react";

import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { CreateScheduledTaskParams } from "./generated/CreateScheduledTaskParams";
import type { ScheduledDestination } from "./generated/ScheduledDestination";
import type { ScheduledRecurrence } from "./generated/ScheduledRecurrence";
import type { ScheduledTask } from "./generated/ScheduledTask";
import type { ScheduledTaskDefinition } from "./generated/ScheduledTaskDefinition";
import type { ScheduledTaskResponse } from "./generated/ScheduledTaskResponse";
import type { UpdateScheduledTaskParams } from "./generated/UpdateScheduledTaskParams";
import { defaultSessionTransport } from "./agentTransports";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";
import { localTimeZone, requestId, timeZones } from "./scheduledTasks";
import { serviceMessage } from "./serviceText";
import { workspaceDisplayName } from "./workspacePaths";

type Kind = ScheduledRecurrence["type"];
type Unit = "minutes" | "hours" | "days";
const UNIT_SECONDS: Record<Unit, number> = { minutes: 60, hours: 3_600, days: 86_400 };

/** The conversation a task is started from, its default destination. */
export interface ScheduleConversation { sessionId: string; title: string; agent: AgentKind; workspacePath: string }

/** A wall-clock date and time in an IANA zone, as an instant. */
export function zonedInstant(date: string, time: string, timeZone: string): number | undefined {
  const [y, m, d] = date.split("-").map(Number), [hh, mm] = time.split(":").map(Number);
  if ([y, m, d, hh, mm].some((part) => !Number.isFinite(part))) return undefined;
  const wall = Date.UTC(y, m - 1, d, hh, mm);
  // The zone's offset at a guess, then again at the corrected instant (a change of offset in between).
  const offset = (at: number) => {
    const parts = Object.fromEntries(new Intl.DateTimeFormat("en-US", { timeZone, hourCycle: "h23", year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" })
      .formatToParts(at).map((part) => [part.type, part.value]));
    return Date.UTC(Number(parts.year), Number(parts.month) - 1, Number(parts.day), Number(parts.hour), Number(parts.minute)) - at;
  };
  const first = wall - offset(wall);
  return wall - offset(first);
}

/** An instant as the date and time inputs show it in a zone. */
export function zonedParts(atMs: number, timeZone: string): { date: string; time: string } {
  const parts = Object.fromEntries(new Intl.DateTimeFormat("en-US", { timeZone, hourCycle: "h23", year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" })
    .formatToParts(atMs).map((part) => [part.type, part.value]));
  return { date: `${parts.year}-${parts.month}-${parts.day}`, time: `${parts.hour}:${parts.minute}` };
}

const pad = (value: number) => String(value).padStart(2, "0");

/**
 * A scheduled task made or changed: a name and its prompt; when -- once,
 * every so long, daily or on chosen weekdays, at a time in an explicit time
 * zone (the service never assumes its machine's); where -- this conversation,
 * or a new conversation of a chosen Agent in a folder each time, optionally in
 * a fresh worktree; and the model and effort it runs with, by default the
 * conversation's own. A prompt that begins with "/" is refused by the
 * scheduler, so the editor says so before it is sent.
 */
export function ScheduledTaskEditor({ task, conversation, agents, folders, onClose, onSaved }: {
  task?: ScheduledTask;
  conversation?: ScheduleConversation;
  agents: AgentDescriptor[];
  /** The folders new conversations can start in: the projects' own. */
  folders: string[];
  onClose: () => void;
  onSaved: (task: ScheduledTask) => void;
}) {
  const text = useUiText().scheduled;
  const locale = useLocale();
  const definition = task?.definition;
  const recurrence = definition?.timing.recurrence;
  const [name, setName] = useState(definition?.name ?? "");
  const [prompt, setPrompt] = useState(definition?.prompt ?? "");
  const [zone, setZone] = useState(definition?.timing.timeZone ?? localTimeZone());
  const [kind, setKind] = useState<Kind>(recurrence?.type ?? "daily");
  const initialOnce = recurrence?.type === "once" ? zonedParts(recurrence.at_unix_ms, zone) : zonedParts(Date.now() + 3_600_000, zone);
  const [date, setDate] = useState(initialOnce.date);
  const [time, setTime] = useState(recurrence && recurrence.type !== "once" && recurrence.type !== "interval" ? `${pad(recurrence.hour)}:${pad(recurrence.minute)}` : recurrence?.type === "once" ? initialOnce.time : "09:00");
  const initialEvery = recurrence?.type === "interval" ? recurrence.every_seconds : 3_600;
  const initialUnit: Unit = initialEvery % 86_400 === 0 ? "days" : initialEvery % 3_600 === 0 ? "hours" : "minutes";
  const [every, setEvery] = useState(String(initialEvery / UNIT_SECONDS[initialUnit]));
  const [unit, setUnit] = useState<Unit>(initialUnit);
  const [weekdays, setWeekdays] = useState<number[]>(recurrence?.type === "weekly" ? recurrence.weekdays : [1, 2, 3, 4, 5]);
  const destination = definition?.destination;
  const sameSession = destination?.type === "same_session" ? destination.session_id : conversation?.sessionId;
  const [where, setWhere] = useState<"same" | "new">(destination ? (destination.type === "same_session" ? "same" : "new") : conversation ? "same" : "new");
  const [folder, setFolder] = useState(destination?.type === "new_session" ? destination.workspace_path : conversation?.workspacePath ?? folders[0] ?? "");
  const available = agents.filter((agent) => agent.available);
  const [agentId, setAgentId] = useState<AgentKind>(destination?.type === "new_session" ? destination.agent : conversation?.agent ?? available[0]?.id ?? "codex");
  const [worktree, setWorktree] = useState(destination?.type === "new_session" ? destination.worktree : false);
  const [model, setModel] = useState(definition?.selection.model ?? "");
  const [effort, setEffort] = useState(definition?.selection.reasoningEffort ?? "");
  const [startPaused, setStartPaused] = useState(false);
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<string>();
  const dialogRef = useModalBehavior(true, onClose);
  const zones = useMemo(() => timeZones(zone), [zone]);
  const agent = agents.find((entry) => entry.id === (where === "same" ? conversation?.agent ?? agentId : agentId));

  const built: { recurrence?: ScheduledRecurrence; problem?: string } = (() => {
    const [hour, minute] = time.split(":").map(Number);
    switch (kind) {
      case "once": {
        const at = zonedInstant(date, time, zone);
        return at === undefined ? {} : { recurrence: { type: "once", at_unix_ms: at } };
      }
      case "interval": {
        const seconds = Math.round(Number(every) * UNIT_SECONDS[unit]);
        if (!Number.isFinite(seconds) || seconds < 60) return {};
        return { recurrence: { type: "interval", anchor_unix_ms: recurrence?.type === "interval" ? recurrence.anchor_unix_ms : Date.now(), every_seconds: seconds } };
      }
      case "daily":
        return Number.isFinite(hour) ? { recurrence: { type: "daily", hour, minute } } : {};
      case "weekly":
        return Number.isFinite(hour) && weekdays.length > 0 ? { recurrence: { type: "weekly", weekdays: [...weekdays].sort((a, b) => a - b), hour, minute } } : {};
    }
  })();
  const slash = prompt.trimStart().startsWith("/");
  const ready = name.trim() !== "" && prompt.trim() !== "" && !slash && built.recurrence !== undefined
    && (where === "same" ? Boolean(sameSession) : Boolean(folder && agent));

  async function save() {
    if (!ready || !built.recurrence) return;
    const target: ScheduledDestination = where === "same" && sameSession
      ? { type: "same_session", session_id: sameSession }
      : { type: "new_session", workspace_path: folder, agent: agentId, transport: defaultSessionTransport(agents.find((entry) => entry.id === agentId)), worktree };
    const next: ScheduledTaskDefinition = {
      name: name.trim(), prompt, timing: { timeZone: zone, recurrence: built.recurrence }, destination: target,
      selection: { ...(model ? { model } : {}), ...(effort ? { reasoningEffort: effort } : {}), ...(definition?.selection.permissionMode ? { permissionMode: definition.selection.permissionMode } : {}), ...(definition?.selection.skillId ? { skillId: definition.selection.skillId } : {}) },
    };
    setSaving(true); setFailure(undefined);
    try {
      const response = task
        ? await callAgentd<ScheduledTaskResponse>("schedule.update", { taskId: task.id, revision: task.revision, definition: next } satisfies UpdateScheduledTaskParams)
        : await callAgentd<ScheduledTaskResponse>("schedule.create", { requestId: requestId(), definition: next, paused: startPaused } satisfies CreateScheduledTaskParams);
      onSaved(response.task);
    } catch (cause) {
      setFailure(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause)));
    } finally { setSaving(false); }
  }

  const conversationTitle = conversation?.title ?? text.thisConversation;
  return <div className="dialog-backdrop" onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
    <div aria-label={task ? text.editTitle : text.newTitle} aria-modal="true" className="schedule-editor" ref={dialogRef} role="dialog" tabIndex={-1}>
      <header><h2>{task ? text.editTitle : text.newTitle}</h2></header>
      <div className="schedule-editor-body">
        <label className="schedule-field"><span>{text.name}</span>
          <input onChange={(event) => setName(event.target.value)} placeholder={text.namePlaceholder} value={name} />
        </label>
        <label className="schedule-field"><span>{text.prompt}</span>
          <textarea onChange={(event) => setPrompt(event.target.value)} placeholder={text.promptPlaceholder} rows={3} value={prompt} />
        </label>
        {slash && <p className="schedule-note is-error" role="alert">{text.noCommands}</p>}
        <fieldset className="schedule-field">
          <legend>{text.when}</legend>
          <div className="schedule-kinds" role="radiogroup" aria-label={text.when}>
            {(["once", "interval", "daily", "weekly"] as const).map((each) => <button aria-checked={kind === each} className={kind === each ? "is-selected" : undefined} key={each} onClick={() => setKind(each)} role="radio" type="button">{text[each]}</button>)}
          </div>
          <div className="schedule-when">
            {kind === "once" && <><label><span>{text.date}</span><input onChange={(event) => setDate(event.target.value)} type="date" value={date} /></label>
              <label><span>{text.time}</span><input onChange={(event) => setTime(event.target.value)} type="time" value={time} /></label></>}
            {kind === "interval" && <label><span>{text.every}</span><input min={1} onChange={(event) => setEvery(event.target.value)} type="number" value={every} />
              <select aria-label={text.every} onChange={(event) => setUnit(event.target.value as Unit)} value={unit}>{(["minutes", "hours", "days"] as const).map((each) => <option key={each} value={each}>{text.unit[each]}</option>)}</select></label>}
            {kind === "weekly" && <div className="schedule-weekdays" role="group" aria-label={text.weekly}>
              {text.weekdays.map((label, index) => <button aria-pressed={weekdays.includes(index + 1)} className={weekdays.includes(index + 1) ? "is-selected" : undefined} key={label}
                onClick={() => setWeekdays((current) => current.includes(index + 1) ? current.filter((day) => day !== index + 1) : [...current, index + 1])} type="button">{label}</button>)}
            </div>}
            {(kind === "daily" || kind === "weekly") && <label><span>{text.time}</span><input onChange={(event) => setTime(event.target.value)} type="time" value={time} /></label>}
            <label><span>{text.timeZone}</span><select onChange={(event) => setZone(event.target.value)} value={zone}>{zones.map((each) => <option key={each} value={each}>{each}</option>)}</select></label>
          </div>
        </fieldset>
        <fieldset className="schedule-field">
          <legend>{text.where}</legend>
          {sameSession && <label className={`schedule-option${where === "same" ? " is-selected" : ""}`}>
            <input checked={where === "same"} name="schedule-where" onChange={() => setWhere("same")} type="radio" />
            <span><strong>{text.thisConversation}</strong><small>{conversationTitle}</small></span>
          </label>}
          <label className={`schedule-option${where === "new" ? " is-selected" : ""}`}>
            <input checked={where === "new"} name="schedule-where" onChange={() => setWhere("new")} type="radio" />
            <span><strong>{text.newConversation}</strong></span>
          </label>
          {where === "new" && <div className="schedule-new">
            <label><span>{text.agent}</span><select onChange={(event) => setAgentId(event.target.value as AgentKind)} value={agentId}>{available.map((entry) => <option key={entry.id} value={entry.id}>{entry.name}</option>)}</select></label>
            <label><span>{text.folder}</span><select onChange={(event) => setFolder(event.target.value)} value={folder}>{[...new Set([folder, ...folders].filter(Boolean))].map((path) => <option key={path} title={path} value={path}>{workspaceDisplayName(path)}</option>)}</select></label>
            <label className="schedule-check"><input checked={worktree} onChange={(event) => setWorktree(event.target.checked)} type="checkbox" /><span>{text.worktree}</span></label>
          </div>}
        </fieldset>
        <fieldset className="schedule-field">
          <legend>{text.controls}</legend>
          <div className="schedule-when">
            <label><span>{text.model}</span><select onChange={(event) => setModel(event.target.value)} value={model}>
              <option value="">{text.keepControls}</option>{(agent?.models ?? []).map((each) => <option key={each} value={each}>{each}</option>)}</select></label>
            <label><span>{text.effort}</span><select onChange={(event) => setEffort(event.target.value)} value={effort}>
              <option value="">{text.keepControls}</option>{(agent?.reasoningEfforts ?? []).map((each) => <option key={each} value={each}>{each}</option>)}</select></label>
          </div>
        </fieldset>
        {!task && <label className="schedule-check"><input checked={startPaused} onChange={(event) => setStartPaused(event.target.checked)} type="checkbox" /><span>{text.startPaused}</span></label>}
        {failure && <p className="schedule-note is-error" role="alert">{failure}</p>}
      </div>
      <footer>
        <button className="button ghost" onClick={onClose} type="button">{text.cancel}</button>
        <button className="button primary" disabled={!ready || saving} onClick={() => void save()} type="button">{task ? text.save : text.create}</button>
      </footer>
    </div>
  </div>;
}
