import { useEffect, useState, type FormEvent, type MouseEvent } from "react";
import type { SessionTasks } from "./generated/SessionTasks";
import type { SessionTaskControlResponse } from "./generated/SessionTaskControlResponse";
import type { SessionTaskOutput } from "./generated/SessionTaskOutput";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { rpcFailure } from "./reviewPresentation";
import { RichMessage } from "./RichMessage";
import { callAgentd } from "./rpc";
import { activeBackgroundCount } from "./sessionTasks";
import { serviceMessage } from "./serviceText";
import { shortDuration, taskKind, taskState, type TaskKind, type TaskState } from "./taskPresentation";
import { shelveTasks } from "./taskShelf";

export interface TaskControls {
  sessionId: string;
  /** This turn's tools that can be sent to the background, by tool call id. */
  backgroundable: ReadonlySet<string>;
  /** Tools running in the background, by tool call id, with their task ids. */
  inBackground?: ReadonlyMap<string, string>;
  /** The Agent keeps a tool's whole output when its row shows less. */
  readsWholeOutput?: boolean;
}

/**
 * One thing asked of a task: its tool sent to the background, the task
 * stopped, a running workflow's live step run again (`task.retry`: the
 * service says when that would land, `SessionTask.retryable`, and refuses a
 * repeat with its own words), or a workflow held and run on (`task.pause`,
 * `task.resume`, from `SessionTask.pausable` and `resumable` alone: Muse
 * Code 1.4.6 and newer, where a held run can come back). A Muse subagent
 * takes the same four -- interrupted, resumed, reopened when stopped -- and
 * is closed for good once its result is ready (`task.close`, from
 * `SessionTask.closable` alone).
 */
export function TaskAction({ sessionId, id, action, label }: { sessionId: string; id: string; action: "background" | "stop" | "retry" | "pause" | "resume" | "close"; label?: string }) {
  const text = useUiText().tasks;
  const locale = useLocale();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  async function run(event: MouseEvent<HTMLButtonElement>) {
    event.preventDefault(); event.stopPropagation();
    if (pending) return;
    setPending(true); setError(undefined);
    try {
      const response = await callAgentd<SessionTaskControlResponse>(`task.${action}`, {
        sessionId, ...(action === "background" ? { toolCallId: id } : { taskId: id }),
      });
      if (!response.accepted) setError(action === "stop" ? text.stopNotApplied : action === "retry" ? text.retryNotApplied : action === "resume" ? text.resumeNotApplied : action === "pause" ? text.pauseNotApplied : action === "close" ? text.closeNotApplied : text.notApplied);
    } catch (cause) {
      const said = cause instanceof Error ? cause.message : String(cause);
      setError(action === "retry" ? rpcFailure(said).message : action === "resume" || action === "pause" || action === "close" || action === "background" ? serviceMessage(locale, said) : String(cause));
    }
    finally { setPending(false); }
  }
  return <span className="task-action"><button aria-label={label ? `${text[action]}: ${label}` : undefined} className={`button ghost compact is-${action}`} disabled={pending} onClick={(event) => void run(event)} title={action === "close" ? text.closeHint : undefined} type="button">{pending ? text.requesting : text[action]}</button>{error && <span role="alert">{error}</span>}</span>;
}

/**
 * The person's own words for a task that takes them: an Antigravity subagent,
 * which is a conversation of its own. At work it takes them at its next step;
 * done or stopped, it runs again on them.
 */
export function TaskMessage({ sessionId, id, label, onSend, errorWords = String }: {
  sessionId: string; id: string; label: string;
  onSend?: (prompt: string) => Promise<SessionTaskControlResponse>;
  errorWords?: (cause: unknown) => string;
}) {
  const text = useUiText().tasks;
  const [words, setWords] = useState("");
  const [pending, setPending] = useState(false);
  const [note, setNote] = useState<{ failed: boolean; text: string }>();
  async function send(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const prompt = words.trim();
    if (!prompt || pending) return;
    setPending(true); setNote(undefined);
    try {
      const response = await (onSend ? onSend(prompt) : callAgentd<SessionTaskControlResponse>("task.message", { sessionId, taskId: id, prompt }));
      if (response.accepted) { setWords(""); setNote({ failed: false, text: text.messageSent }); }
      else setNote({ failed: true, text: text.messageNotTaken });
    } catch (cause) { setNote({ failed: true, text: errorWords(cause) }); }
    finally { setPending(false); }
  }
  return <form className="task-message" onSubmit={(event) => void send(event)}>
    <div className="task-message-row">
      <input aria-label={text.messageTo(label)} disabled={pending} onChange={(event) => { setWords(event.target.value); setNote(undefined); }} placeholder={text.messagePlaceholder} type="text" value={words} />
      <button className="button secondary compact" disabled={pending || !words.trim()} type="submit">{pending ? text.requesting : text.sendMessage}</button>
    </div>
    {note && <small role={note.failed ? "alert" : "status"}>{note.text}</small>}
  </form>;
}

/**
 * A conversation's background tasks, in the background view of the right-hand
 * dock: one quiet row a task (shared with the
 * phone's Tasks page). What is at hand is on top; the rest is under
 * Completed, folded, and the user clears it from the list (after
 * Claude's desktop; `taskShelf`). It was a strip across the conversation,
 * above the composer.
 */
export function BackgroundTasks({ sessionId, tasks, connected, raised, cleared, onClear }: {
  sessionId: string; tasks: SessionTasks | undefined; connected: boolean;
  /** Failures not looked at before the view opened, by `taskKey`: they stay on top. */
  raised?: ReadonlySet<string>;
  /** What the user cleared from the list. */
  cleared?: ReadonlySet<string>;
  onClear?: (keys: string[]) => void;
}) {
  const text = useUiText().tasks;
  const [completedOpen, setCompletedOpen] = useState(false);
  const observed = Boolean(connected && tasks?.observing);
  const shelf = shelveTasks(tasks, { observed, raised, cleared });
  if (!tasks || shelf.empty) return null;
  const live = new Map(tasks.liveBackground.map((task) => [task.id, task]));
  const count = activeBackgroundCount(tasks);
  const row = (task: SessionTasks["items"][number]) => <TaskRow key={task.id} ambient={live.get(task.id)?.ambient ?? task.ambient} observed={observed}
    running={shelf.live.has(task.id)} sessionId={sessionId} task={task} />;
  return <section aria-label={text.title} className="background-section session-tasks">
    <div className="background-section-heading">
      <strong>{text.title}</strong><span>{!observed ? text.activityUnknown : count ? text.active(count) : text.noActive}</span>
      {onClear && shelf.clearable.length > 0 && <button aria-label={text.clearCompleted} className="background-clear" title={text.clearCompleted} type="button"
        onClick={() => { onClear(shelf.clearable); setCompletedOpen(false); }}><Icon name="trash" size={14} /></button>}
    </div>
    {(!connected || !tasks.observing) && <p className="task-observation-note">{text.notObserved}</p>}
    {tasks.observationError && <p role="alert">{tasks.observationError}</p>}
    {shelf.atHand.length > 0 && <ul className="task-rows">{shelf.atHand.map(row)}</ul>}
    {shelf.finished.length > 0 && <div className="task-completed">
      <button aria-expanded={completedOpen} className="task-completed-toggle" onClick={() => setCompletedOpen((open) => !open)} type="button">
        {text.completed(shelf.finished.length)}
        <span aria-hidden="true" className={`task-row-chevron${completedOpen ? " expanded" : ""}`}><Icon name="chevron" size={12} /></span>
      </button>
      {completedOpen && <ul className="task-rows">{shelf.finished.map(row)}</ul>}
    </div>}
    {shelf.update && <p className="task-agent-message"><strong>{text.agentUpdate}</strong> {shelf.update}</p>}
  </section>;
}

/** A task's state at a glance: what it is (a subagent, a workflow, a schedule) or how its command stands. */
function TaskMark({ kind, state }: { kind: TaskKind; state: TaskState }) {
  const icon = kind === "subagent" ? "agent" : kind === "workflow" ? "recipe" : kind === "schedule" ? "history"
    : state === "done" ? "check" : state === "failed" ? "close" : state === "stopped" ? "stop" : state === "waiting" ? "history" : "command";
  return <span aria-hidden="true" className={`task-mark is-${kind} is-${state}`}>
    {kind === "command" && state === "running" ? <i /> : <Icon name={icon} size={icon === "stop" ? 11 : 13} />}
  </span>;
}

/**
 * One task as one row: its mark, its name, its command in a quiet mono line
 * (or a subagent's model), and on the right how it stands, how long it took
 * or how it ended. A press opens the rest -- its report, a message for it,
 * its directory and usage -- which the row keeps out of the way; a task at
 * work keeps its controls and its output in reach.
 */
function TaskRow({ sessionId, task, running, observed, ambient }: { sessionId: string; task: SessionTasks["items"][number]; running: boolean; observed: boolean; ambient: boolean }) {
  const text = useUiText().tasks;
  const [open, setOpen] = useState(false);
  const kind = taskKind(task);
  const state = taskState(task, running);
  // A prompt the Agent runs on a schedule (Grok Build's /loop): its runs
  // are the Agent's own, with no output of the schedule to read here.
  const schedule = task.kind === "loop";
  const reported = task.status ? (text.status as Record<string, string>)[task.status] ?? task.status : text.unknown;
  const status = !running && ["pending", "waitingApproval", "running", "inProgress", "paused", "scheduled"].includes(task.status ?? "") ? text.lastReported(reported) : reported;
  const took = task.durationMs !== undefined ? shortDuration(task.durationMs, text) : undefined;
  const meta = (running ? (schedule ? text.status.scheduled : task.status === "waitingApproval" ? text.status.waitingApproval : text.backgroundRunning)
    : state === "failed" && task.exitCode !== undefined ? text.exitCode(task.exitCode)
    : took ?? status) + (ambient ? ` · ${text.ambient}` : "");
  const label = task.description || task.id;
  const kindLabel = kind === "workflow" ? text.workflow(task.workflowName) : kind === "subagent" ? text.subagent : kind === "schedule" ? text.schedule : undefined;
  const line = kind === "command" ? task.summary : [task.model, task.reasoningEffort].filter(Boolean).join(" · ") || task.summary;
  // A held workflow is not live; the service says when it runs on.
  const resumable = observed && task.resumable;
  const actions = running || resumable;
  return <li className={`task-row is-${state}${open ? " is-open" : ""}`}>
    <button aria-expanded={open} className="task-row-head" onClick={() => setOpen((value) => !value)} title={label} type="button">
      <TaskMark kind={kind} state={state} />
      <span className="task-row-text">
        <span className="task-row-title">{kindLabel && <span className="task-row-kind">{kindLabel}</span>}<strong>{label}</strong></span>
        {line && <span className={kind === "command" ? "task-row-command" : "task-row-line"}>{line}</span>}
      </span>
      <span className="task-row-meta">{meta}</span>
      {/* It opens: its report, a message for it, its other controls. */}
      <span aria-hidden="true" className={`task-row-chevron${open ? " expanded" : ""}`}><Icon name="chevron" size={12} /></span>
    </button>
    {(actions || open) && <div className="task-row-body">
      {/* Its controls and its output in one quiet line, as the phone's row has them. */}
      {(actions || (open && !schedule)) && <div className="task-row-actions">
        {/* The service says when each lands: a workflow's live step, a stopped
            Muse subagent reopened, a running one interrupted, a ready one closed. */}
        {observed && task.retryable && <TaskAction sessionId={sessionId} id={task.id} action="retry" label={label} />}
        {observed && task.pausable && <TaskAction sessionId={sessionId} id={task.id} action="pause" label={label} />}
        {resumable && <TaskAction sessionId={sessionId} id={task.id} action="resume" label={label} />}
        {running && <TaskAction sessionId={sessionId} id={task.id} action="stop" label={label} />}
        {observed && !running && task.closable && <TaskAction sessionId={sessionId} id={task.id} action="close" label={label} />}
        {(running || open) && !schedule && <TaskOutput key={`${sessionId}:${task.id}`} sessionId={sessionId} taskId={task.id} running={running} />}
      </div>}
      {open && task.error && <p role="alert">{task.error}</p>}
      {/* A finished subagent's own last whole message, which the Agent may
          never forward to the conversation (an Antigravity team's report). */}
      {open && task.report?.text.trim() && <details className="task-output task-report">
        <summary>{text.finalReport}</summary>
        <RichMessage onOpenReference={() => undefined} workspacePath="">{task.report.text}</RichMessage>
        {!!task.report.omittedBytes && <small>{text.outputTruncated(task.report.omittedBytes)}</small>}
      </details>}
      {open && task.acceptsMessages && observed && <TaskMessage id={task.id} label={label} sessionId={sessionId} />}
      {open && <small className="task-row-facts">{[
        status,
        task.exitCode !== undefined ? text.exitCode(task.exitCode) : undefined,
        task.durationMs !== undefined ? text.duration(task.durationMs) : undefined,
      ].filter(Boolean).join(" · ")}</small>}
      {open && task.usage && <small>{text.usage(task.usage.tokens, task.usage.toolCalls, task.usage.durationMs)}</small>}
      {open && task.cwd && <small>{text.directory}<code>{task.cwd}</code></small>}
      {open && task.outputFile && <small>{text.output}<code>{task.outputFile}</code></small>}
    </div>}
  </li>;
}

function TaskOutput({ sessionId, taskId, running }: { sessionId: string; taskId: string; running: boolean }) {
  const text = useUiText().tasks;
  const [open, setOpen] = useState(false);
  const [output, setOutput] = useState<SessionTaskOutput>();
  const [error, setError] = useState<string>();
  const [refresh, setRefresh] = useState(0);
  useEffect(() => {
    if (!open) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function read() {
      try {
        const next = await callAgentd<SessionTaskOutput>("task.read", { sessionId, taskId });
        if (!disposed) { setOutput(next); setError(undefined); }
      } catch (cause) {
        if (!disposed) setError(String(cause));
      }
      if (!disposed && running) timer = setTimeout(() => void read(), 5000);
    }
    void read();
    return () => { disposed = true; clearTimeout(timer); };
  }, [open, sessionId, taskId, running, refresh]);
  return <details className="task-output" onToggle={(event) => setOpen(event.currentTarget.open)}>
    <summary>{text.viewOutput}</summary>
    {open && <>
      <button className="text-button" onClick={() => setRefresh((value) => value + 1)} type="button">{text.refreshOutput}</button>
      {error && <p role="alert">{error}</p>}
      {output ? <>
        <pre>{output.output?.text || text.noOutput}</pre>
        {!!output.output?.omittedBytes && <small>{text.outputTruncated(output.output.omittedBytes)}</small>}
      </> : !error && <p>{text.readingOutput}</p>}
    </>}
  </details>;
}
