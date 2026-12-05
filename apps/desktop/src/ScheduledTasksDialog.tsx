import { useState } from "react";

import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { ListScheduledRunsResponse } from "./generated/ListScheduledRunsResponse";
import type { ScheduledRun } from "./generated/ScheduledRun";
import type { ScheduledTask } from "./generated/ScheduledTask";
import type { ScheduledTaskResponse } from "./generated/ScheduledTaskResponse";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";
import { activeRun, moment, orderedTasks, recurrenceSummary, requestId, useScheduledTasks } from "./scheduledTasks";
import { ScheduledTaskEditor, type ScheduleConversation } from "./ScheduledTaskEditor";
import { serviceMessage } from "./serviceText";
import { formatTokens } from "./contextUsage";
import { workspaceDisplayName } from "./workspacePaths";

/**
 * Every scheduled task, from the Synchord menu: each one's name, when
 * and where it runs, its next time or that it is paused, what runs now and how
 * the last ones went, with Run now, Pause or Resume, Edit and Delete; opened,
 * its recent runs, each leading to the conversation it ran in. The service
 * owns the clock and the ledger; this page reads them and asks for changes
 * with the task's revision, reading again when another place changed it.
 */
export function ScheduledTasksDialog({ connected, sessions, agents, folders, onClose, onOpenConversation }: {
  connected: boolean;
  sessions: DurableSession[];
  agents: AgentDescriptor[];
  folders: string[];
  onClose: () => void;
  onOpenConversation: (sessionId: string) => void;
}) {
  const ui = useUiText();
  const text = ui.scheduled;
  const { listing, failure, refresh } = useScheduledTasks(connected);
  const [editing, setEditing] = useState<{ task?: ScheduledTask; conversation?: ScheduleConversation }>();
  const [removing, setRemoving] = useState<ScheduledTask>();
  const dialogRef = useModalBehavior(!editing && !removing, onClose);
  const tasks = orderedTasks(listing?.tasks ?? []);
  return <div className="dialog-backdrop" onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
    <div aria-label={text.title} aria-modal="true" className="agent-status-dialog schedule-dialog" ref={dialogRef} role="dialog" tabIndex={-1}>
      <header>
        <div><h2>{text.title}</h2><p>{text.description}</p></div>
        <div className="agent-status-actions">
          <button className="button secondary compact" disabled={!connected} onClick={() => setEditing({})} type="button">{text.add}</button>
          <button aria-label={ui.agentStatus.close} className="dialog-close" onClick={onClose} title={ui.agentStatus.close} type="button"><Icon name="close" size={14} /></button>
        </div>
      </header>
      <div className="agent-status-body">
        {failure && <p className="schedule-note is-error" role="alert">{failure}</p>}
        {listing && tasks.length === 0 && <p className="schedule-empty">{text.empty}</p>}
        <div className="schedule-list">
          {tasks.map((task) => <TaskCard agents={agents} key={task.id} listingRun={activeRun(listing, task.id)} onChanged={() => void refresh()}
            onEdit={() => setEditing({ task })} onOpenConversation={onOpenConversation} onRemove={() => setRemoving(task)} sessions={sessions} task={task} />)}
        </div>
      </div>
    </div>
    {editing && <ScheduledTaskEditor agents={agents} conversation={editing.conversation} folders={folders} onClose={() => setEditing(undefined)}
      onSaved={() => { setEditing(undefined); void refresh(); }} task={editing.task} />}
    {removing && <RemoveTask onClose={() => setRemoving(undefined)} onRemoved={() => { setRemoving(undefined); void refresh(); }} task={removing} />}
  </div>;
}

function TaskCard({ task, listingRun, sessions, agents, onEdit, onRemove, onChanged, onOpenConversation }: {
  task: ScheduledTask;
  listingRun: ScheduledRun | undefined;
  sessions: DurableSession[];
  agents: AgentDescriptor[];
  onEdit: () => void;
  onRemove: () => void;
  onChanged: () => void;
  onOpenConversation: (sessionId: string) => void;
}) {
  const text = useUiText().scheduled;
  const locale = useLocale();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string>();
  const [history, setHistory] = useState<ScheduledRun[]>();
  const { definition } = task;
  const destination = definition.destination;
  const where = destination.type === "same_session"
    ? text.inConversation(sessions.find((saved) => saved.sessionId === destination.session_id)?.title || text.thisConversation)
    : `${text.inNew(agents.find((agent) => agent.id === destination.agent)?.name ?? destination.agent, workspaceDisplayName(destination.workspace_path))}${destination.worktree ? ` · ${text.inWorktree}` : ""}`;
  const now = Date.now();

  async function act(method: string, extra: Record<string, unknown> = {}) {
    setBusy(true); setFailure(undefined);
    try {
      await callAgentd<ScheduledTaskResponse>(method, { taskId: task.id, revision: task.revision, ...extra });
      onChanged();
      if (history) void loadHistory();
    } catch (cause) {
      const said = cause instanceof Error ? cause.message : String(cause);
      // Another place changed it first: read it again rather than act on the old one.
      setFailure(/revision/i.test(said) ? text.stale : serviceMessage(locale, said));
      onChanged();
    } finally { setBusy(false); }
  }
  async function loadHistory() {
    try {
      setHistory((await callAgentd<ListScheduledRunsResponse>("schedule.runs", { taskId: task.id, beforeSequence: null, limit: 10 })).runs);
    } catch (cause) { setFailure(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause))); }
  }

  return <section className={`schedule-card${task.paused ? " is-paused" : ""}`} aria-label={definition.name}>
    <div className="schedule-card-top">
      <Icon name="schedule" size={16} />
      <strong>{definition.name}</strong>
      <span className="schedule-card-state">{listingRun ? text.running : task.paused ? text.paused : task.nextRunAtUnixMs !== null ? text.next(moment(locale, task.nextRunAtUnixMs, now, definition.timing.timeZone)) : ""}</span>
    </div>
    <p className="schedule-card-when">{recurrenceSummary(text, locale, definition.timing.recurrence, definition.timing.timeZone)} · {definition.timing.timeZone}</p>
    <p className="schedule-card-where">{where}</p>
    <p className="schedule-card-prompt">{definition.prompt}</p>
    <div className="schedule-card-actions">
      {listingRun
        ? <>{listingRun.sessionId && <button className="text-button" onClick={() => onOpenConversation(listingRun.sessionId!)} type="button">{text.open}</button>}
          <button className="text-button" disabled={busy} onClick={() => void act("schedule.stop", { runId: listingRun.id })} type="button">{text.stop}</button></>
        : <button className="text-button" disabled={busy} onClick={() => void act("schedule.runNow", { requestId: requestId() })} type="button">{text.runNow}</button>}
      <button className="text-button" disabled={busy} onClick={() => void act(task.paused ? "schedule.resume" : "schedule.pause")} type="button">{task.paused ? text.resume : text.pause}</button>
      <button className="text-button" disabled={busy} onClick={onEdit} type="button">{text.edit}</button>
      <button className="text-button danger" disabled={busy} onClick={onRemove} type="button">{text.remove}</button>
      <button aria-expanded={history !== undefined} className="text-button schedule-history-toggle" onClick={() => { if (history) setHistory(undefined); else void loadHistory(); }} type="button">
        {text.history}<Icon name="chevron" size={12} />
      </button>
    </div>
    {failure && <p className="schedule-note is-error" role="alert">{failure}</p>}
    {history && (history.length === 0 ? <p className="schedule-empty">{text.noRuns}</p>
      : <ul className="schedule-runs">{history.map((run) => <RunRow key={run.id} onOpenConversation={onOpenConversation} run={run} timeZone={definition.timing.timeZone} />)}</ul>)}
  </section>;
}

function RunRow({ run, timeZone, onOpenConversation }: { run: ScheduledRun; timeZone: string; onOpenConversation: (sessionId: string) => void }) {
  const text = useUiText().scheduled;
  const locale = useLocale();
  const seconds = run.usage.elapsedMs === null ? undefined : Math.max(1, Math.round(run.usage.elapsedMs / 1000));
  const facts = [
    moment(locale, run.startedAtUnixMs ?? run.scheduledAtUnixMs, Date.now(), timeZone),
    run.manual ? text.manual : undefined,
    seconds !== undefined ? new Intl.NumberFormat(locale, { style: "unit", unit: seconds >= 60 ? "minute" : "second", unitDisplay: "narrow" }).format(seconds >= 60 ? Math.round(seconds / 60) : seconds) : undefined,
    run.usage.tokens ? text.tokens(formatTokens(run.usage.tokens.tokens)) : undefined,
    run.outputChanged === false ? text.unchanged : undefined,
  ].filter(Boolean).join(" · ");
  return <li className={`schedule-run is-${run.status}`}>
    <span className="schedule-run-status">{text.status[run.status] ?? run.status}</span>
    {/* A finished run's detail is only its turn's stop reason ("completed"); any other says why, as the service said it. */}
    <span className="schedule-run-facts">{facts}{run.detail && run.status !== "completed" && <small>{serviceMessage(locale, run.detail)}</small>}</span>
    {run.sessionId && <button className="text-button" onClick={() => onOpenConversation(run.sessionId!)} type="button">{text.open}</button>}
  </li>;
}

function RemoveTask({ task, onClose, onRemoved }: { task: ScheduledTask; onClose: () => void; onRemoved: () => void }) {
  const text = useUiText().scheduled;
  const locale = useLocale();
  const [failure, setFailure] = useState<string>();
  const ref = useModalBehavior(true, onClose);
  async function remove() {
    try {
      await callAgentd<ScheduledTaskResponse>("schedule.delete", { taskId: task.id, revision: task.revision });
      onRemoved();
    } catch (cause) { setFailure(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause))); }
  }
  return <div aria-label={text.removeTitle(task.definition.name)} aria-modal="true" className="git-confirm" ref={ref} role="alertdialog" tabIndex={-1}><div>
    <strong>{text.removeTitle(task.definition.name)}</strong>
    <p>{text.removeBody}</p>
    {failure && <p className="schedule-note is-error" role="alert">{failure}</p>}
    <div>
      <button onClick={onClose} type="button">{text.cancel}</button>
      <button className="danger" onClick={() => void remove()} type="button">{text.remove}</button>
    </div>
  </div></div>;
}
