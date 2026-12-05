import { useState } from "react";

import type { SessionTaskControlResponse } from "../generated/SessionTaskControlResponse";
import { useLocale, useUiText } from "../locale";
import type { PhoneTaskGroup } from "../phoneContract";
import { RichMessage } from "../RichMessage";
import { TaskMessage } from "../SessionTasksStrip";
import { CommandId, type Gateway, refusalIn } from "./gateway";

function PhoneTaskMessage({ sessionId, taskId, label, gateway }: {
  sessionId: string; taskId: string; label: string; gateway: Gateway;
}) {
  const text = useUiText().phone.session;
  const locale = useLocale();
  const [command] = useState(() => new CommandId());
  return <TaskMessage
    errorWords={(cause) => refusalIn(locale, cause, text.outcomeUnknown)}
    id={taskId}
    label={label}
    onSend={(prompt) => command.run<SessionTaskControlResponse>(gateway, "task.message", { sessionId, taskId, prompt })}
    sessionId={sessionId}
  />;
}

export function TasksSection({ group, gateway, operations }: { group: PhoneTaskGroup; gateway: Gateway; operations: boolean }) {
  const text = useUiText();
  const locale = useLocale();
  const tasks = group.tasks;
  const [stopping, setStopping] = useState<string>();
  const [failed, setFailed] = useState<string>();
  const [command] = useState(() => new CommandId());
  if (!tasks) return null;
  const live = new Set(tasks.liveBackground.map((task) => task.id));
  if (!tasks.items.length && !live.size) return null;
  const statusWords = text.tasks.status as Record<string, string>;

  async function stop(taskId: string) {
    setStopping(taskId);
    setFailed(undefined);
    try {
      const { accepted } = await command.run<SessionTaskControlResponse>(gateway, "task.stop", { sessionId: group.sessionId, taskId });
      if (!accepted) setFailed(text.phone.session.taskNotStopped);
    } catch (cause) {
      setFailed(refusalIn(locale, cause, text.phone.session.outcomeUnknown));
    } finally {
      setStopping(undefined);
    }
  }

  return (
    <details className="phone-tasks" open={live.size > 0}>
      <summary>{text.phone.session.tasks}{live.size ? ` · ${text.tasks.active(live.size)}` : ""}</summary>
      {!tasks.observing && <p className="phone-muted">{text.tasks.notObserved}</p>}
      <ul>{tasks.items.map((task) => {
        const running = tasks.observing && live.has(task.id);
        const status = running ? (task.status === "waitingApproval" ? statusWords.waitingApproval : text.tasks.backgroundRunning)
          : task.status ? statusWords[task.status] ?? task.status : text.tasks.unknown;
        return <li key={task.id}>
          <div className="phone-task-heading">
            <span><strong>{task.description || task.id}</strong><small>{status}{task.summary ? ` · ${task.summary}` : ""}</small></span>
            {running && operations && <button className="button secondary compact" disabled={stopping !== undefined} onClick={() => void stop(task.id)} type="button">{text.phone.session.stopTask}</button>}
          </div>
          {task.report?.text.trim() && <details className="task-output task-report">
            <summary>{text.tasks.finalReport}</summary>
            <RichMessage onOpenReference={() => undefined} workspacePath="">{task.report.text}</RichMessage>
            {!!task.report.omittedBytes && <small>{text.tasks.outputTruncated(task.report.omittedBytes)}</small>}
          </details>}
          {operations && tasks.observing && task.acceptsMessages && <PhoneTaskMessage
            gateway={gateway} key={`${group.sessionId}:${task.id}`} label={task.description || task.id}
            sessionId={group.sessionId} taskId={task.id}
          />}
        </li>;
      })}</ul>
      {failed && <p className="phone-error" role="alert">{failed}</p>}
    </details>
  );
}
