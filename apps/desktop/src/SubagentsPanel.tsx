import { useEffect, useMemo, useRef, useState } from "react";

import { subagentPreviewReason } from "./agentdText";
import type { ListSubagentsResponse } from "./generated/ListSubagentsResponse";
import type { ReadSubagentResponse } from "./generated/ReadSubagentResponse";
import type { SessionTasks } from "./generated/SessionTasks";
import type { SubagentItem } from "./generated/SubagentItem";
import type { SubagentSummary } from "./generated/SubagentSummary";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { RichMessage } from "./RichMessage";
import { callAgentd } from "./rpc";
import { TaskAction, TaskMessage } from "./SessionTasksStrip";
import type { WorkspaceReference } from "./workspaceReferences";

/** How often a visible view reads again: there is no event for a subagent. */
const REFRESH_MS = 4000;

/** A subagent's name as the contract ranks it: its path, its name, its id. */
function label(subagent: SubagentSummary): string {
  return subagent.agentPath || subagent.name || subagent.id;
}

/**
 * Reads `read` now and again every few seconds while the view can be seen,
 * replacing what it had; stops at the first failure, which it keeps to say.
 */
function useSnapshot<T>(read: (() => Promise<T>) | undefined, frame: React.RefObject<HTMLElement | null>) {
  const [value, setValue] = useState<T>();
  const [failure, setFailure] = useState<string>();
  const [generation, setGeneration] = useState(0);
  useEffect(() => {
    if (!read) return;
    let live = true;
    let timer: number | undefined;
    let readOnce = false;
    const once = () => {
      // A panel tab kept but not shown (behind the conversation's tab) waits.
      if (readOnce && frame.current?.offsetParent === null) {
        timer = window.setTimeout(once, REFRESH_MS);
        return;
      }
      read()
        .then((next) => {
          if (!live) return;
          readOnce = true;
          setValue(next);
          setFailure(undefined);
          timer = window.setTimeout(once, REFRESH_MS);
        })
        .catch((cause) => { if (live) setFailure(cause instanceof Error ? cause.message : String(cause)); });
    };
    setFailure(undefined);
    once();
    return () => { live = false; window.clearTimeout(timer); };
  }, [read, generation, frame]);
  return { value, failure, retry: () => setGeneration((next) => next + 1) };
}

/**
 * A Codex conversation's subagents (C8), from `/agents`, `/agent` or
 * `/subagents`: read-only snapshots of the threads Codex started under it,
 * refreshed while the view is open. The view itself is read-only and infers
 * nothing: idle is not finished, and a history Codex omitted part of says so.
 * Where the Agent's child is also one of the conversation's tasks (Claude
 * Code, Grok Build and Muse Code name it, `taskId`), that task's own controls
 * are offered beside its history: Stop while it runs, and words when it takes
 * them; a Muse child also its interrupt, resume, reopen and close, each where
 * the task says it lands. Codex names no task, and its children stay read-only.
 */
export function SubagentsPanel({ sessionId, agentName, workspacePath, onOpenReference, tasks, connected = false, controlsElsewhere }: {
  sessionId: string;
  agentName: string;
  workspacePath: string;
  onOpenReference: (reference: WorkspaceReference) => void;
  /** The conversation's tasks: a child that names one (`taskId`) takes that task's stop and words here. */
  tasks?: SessionTasks;
  connected?: boolean;
  /** Where a child's task controls are, said of one that names a task, when they are not here (the phone page's Tasks). */
  controlsElsewhere?: string;
}) {
  const text = useUiText().subagents;
  const locale = useLocale();
  const when = useMemo(() => new Intl.DateTimeFormat(locale, { timeStyle: "short" }), [locale]);
  const frame = useRef<HTMLElement>(null);
  const [selected, setSelected] = useState<string>();
  const readList = useMemo(() => () => callAgentd<ListSubagentsResponse>("session.subagents.list", { sessionId }), [sessionId]);
  const readOne = useMemo(() => selected ? () => callAgentd<ReadSubagentResponse>("session.subagents.read", { sessionId, subagentId: selected }) : undefined, [sessionId, selected]);
  const list = useSnapshot(selected ? undefined : readList, frame);
  const detail = useSnapshot(readOne, frame);

  const status = (subagent: SubagentSummary) => <span className={`subagent-status is-${subagent.status}`}>{text.status[subagent.status]}</span>;
  // What the child itself reported it ran on (Codex's activity, Claude Code's
  // child messages, Antigravity's generation); unreported says nothing.
  const ranOn = (subagent: SubagentSummary) => {
    const said = [subagent.model, subagent.reasoningEffort].filter(Boolean).join(" · ");
    return said ? <small className="subagent-model" title={text.ranOn}>{said}</small> : null;
  };
  const observed = connected && !!tasks?.observing;
  const running = (taskId: string) => observed && tasks!.liveBackground.some((task) => task.id === taskId);
  const takesWords = (taskId: string) => observed && tasks!.items.some((task) => task.id === taskId && task.acceptsMessages);
  const task = (taskId: string) => observed ? tasks!.items.find((item) => item.id === taskId) : undefined;

  if (selected) {
    const shown = detail.value?.subagent;
    return (
      <section aria-label={text.title} className="subagents" ref={frame}>
        <div className="subagents-head">
          <button className="text-button" onClick={() => setSelected(undefined)} type="button"><Icon name="chevron" size={13} />{text.all}</button>
          {shown && <strong title={shown.id}>{label(shown)}</strong>}
          {shown && status(shown)}
          {shown && ranOn(shown)}
          {shown?.taskId && task(shown.taskId)?.pausable && <TaskAction action="pause" id={shown.taskId} label={label(shown)} sessionId={sessionId} />}
          {shown?.taskId && task(shown.taskId)?.resumable && <TaskAction action="resume" id={shown.taskId} label={label(shown)} sessionId={sessionId} />}
          {shown?.taskId && task(shown.taskId)?.retryable && <TaskAction action="retry" id={shown.taskId} label={label(shown)} sessionId={sessionId} />}
          {shown?.taskId && running(shown.taskId) && <TaskAction action="stop" id={shown.taskId} label={label(shown)} sessionId={sessionId} />}
          {shown?.taskId && !running(shown.taskId) && task(shown.taskId)?.closable && <TaskAction action="close" id={shown.taskId} label={label(shown)} sessionId={sessionId} />}
        </div>
        {shown?.taskId && takesWords(shown.taskId)
          ? <><p className="subagents-note">{text.takesWords(agentName)}</p><TaskMessage id={shown.taskId} key={shown.taskId} label={label(shown)} sessionId={sessionId} /></>
          : <p className="subagents-note">{shown?.taskId && controlsElsewhere ? controlsElsewhere : text.readOnly(agentName)}</p>}
        {detail.failure && <Failure message={detail.failure} onRetry={detail.retry} retryLabel={text.refresh} />}
        {!detail.value && !detail.failure && <p className="subagents-note">{text.loading}</p>}
        {detail.value?.itemsOmitted && <p className="subagents-note">{text.itemsOmitted}</p>}
        {detail.value && detail.value.items.length === 0 && <p className="subagents-note">{text.noItems}</p>}
        {detail.value && <ol className="subagent-items">
          {detail.value.items.map((item) => <li className={`subagent-item is-${item.kind}`} key={item.id}>
            <Item item={item} onOpenReference={onOpenReference} text={text} workspacePath={workspacePath} />
          </li>)}
        </ol>}
      </section>
    );
  }

  return (
    <section aria-label={text.title} className="subagents" ref={frame}>
      <p className="subagents-note">{text.intro(agentName)}</p>
      {list.failure && <Failure message={list.failure} onRetry={list.retry} retryLabel={text.refresh} />}
      {!list.value && !list.failure && <p className="subagents-note">{text.loading}</p>}
      {list.value && list.value.subagents.length === 0 && <p className="subagents-note">{text.empty(agentName)}</p>}
      {list.value && list.value.subagents.length > 0 && <ul className="subagents-list">
        {list.value.subagents.map((subagent) => <li key={subagent.id}>
          <button onClick={() => setSelected(subagent.id)} title={subagent.id} type="button">
            <span className="subagents-row">
              <strong>{label(subagent)}</strong>
              {status(subagent)}
              {ranOn(subagent)}
              {subagent.updatedAtUnixMs !== undefined && <small>{when.format(subagent.updatedAtUnixMs)}</small>}
            </span>
            {subagent.lastMessage
              ? <span className="subagents-preview">{subagent.lastMessage.text}</span>
              : <span className="subagents-preview is-missing">{subagent.lastMessageUnavailableReason ? text.previewUnavailable(subagentPreviewReason(locale, subagent.lastMessageUnavailableReason)) : text.noMessage}</span>}
          </button>
        </li>)}
      </ul>}
      {list.value?.subagentsOmitted && <p className="subagents-note">{text.omitted}</p>}
    </section>
  );
}

function Failure({ message, onRetry, retryLabel }: { message: string; onRetry: () => void; retryLabel: string }) {
  return <p className="subagents-failure" role="alert">{message} <button className="text-button" onClick={onRetry} type="button">{retryLabel}</button></p>;
}

function Item({ item, text, workspacePath, onOpenReference }: {
  item: SubagentItem;
  text: ReturnType<typeof useUiText>["subagents"];
  workspacePath: string;
  onOpenReference: (reference: WorkspaceReference) => void;
}) {
  const body = item.kind === "assistant_message"
    ? <RichMessage onOpenReference={onOpenReference} workspacePath={workspacePath}>{item.text}</RichMessage>
    : item.kind === "tool" ? <pre>{item.text}</pre> : <p>{item.text}</p>;
  return <>
    <small className="subagent-item-kind">{text.kind[item.kind]}</small>
    {body}
    {item.contentOmitted && <small className="subagents-note">{text.contentOmitted}</small>}
  </>;
}
