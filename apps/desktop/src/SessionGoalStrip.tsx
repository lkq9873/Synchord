import { useState } from "react";
import type { GoalStatus } from "./generated/GoalStatus";
import type { SessionGoal } from "./generated/SessionGoal";
import type { SessionGoalAction } from "./generated/SessionGoalAction";
import type { SetSessionGoalResponse } from "./generated/SetSessionGoalResponse";
import { useUiText } from "./locale";
import { callAgentd } from "./rpc";

/** Statuses a goal can be resumed from. A spent token budget would only stop it again. */
const RESUMABLE: ReadonlySet<GoalStatus> = new Set(["paused", "blocked", "usage_limited"]);

/**
 * The goal the Agent keeps working toward on its own -- Codex's thread goal,
 * Muse Code's session goal -- with the controls the Agent gives it, and the
 * progress it reports. An active goal with no turn running was stopped: the
 * Agent continues it after the next message, or on Continue.
 */
export function SessionGoalStrip({ sessionId, goal, running, connected, editable = false, pauses = true, prepare, onError }: {
  sessionId: string;
  goal: SessionGoal | undefined;
  running: boolean;
  connected: boolean;
  /** Whether the Agent changes a goal's objective in place (Codex, Muse Code). */
  editable?: boolean;
  /** Whether the Agent pauses and resumes a goal: Claude Code's is set and cleared only (2.1.329). */
  pauses?: boolean;
  /** Start the conversation's Agent first, when it was opened from its record. */
  prepare?: () => Promise<boolean>;
  onError: (cause: unknown) => void;
}) {
  const text = useUiText().goal;
  const [pending, setPending] = useState<SessionGoalAction["type"]>();
  /** The objective being edited, while it is. */
  const [draft, setDraft] = useState<string>();
  if (!goal) return null;
  async function act(action: SessionGoalAction): Promise<boolean> {
    if (pending) return false;
    setPending(action.type);
    try {
      if (prepare && !(await prepare())) return false;
      await callAgentd<SetSessionGoalResponse>("session.setGoal", { sessionId, action });
      return true;
    } catch (cause) {
      onError(cause);
      return false;
    } finally {
      setPending(undefined);
    }
  }
  async function saveEdit() {
    const objective = draft?.trim();
    if (!objective || objective === goal?.objective) { setDraft(undefined); return; }
    if (await act({ type: "edit", objective })) setDraft(undefined);
  }
  const stopped = goal.status === "active" && !running;
  // Muse passes an estimate over 100 through; the bar stops at full.
  const percent = goal.percentComplete === undefined ? undefined : Math.min(100, Math.max(0, goal.percentComplete));
  const actions: Array<[string, SessionGoalAction]> = [];
  if (!pauses) {
    // Cleared only; its Stop hook carries on, or the turn is stopped.
  } else if (goal.status === "active") {
    if (stopped) actions.push([text.continue, { type: "resume" }]);
    actions.push([text.pause, { type: "pause" }]);
  } else if (RESUMABLE.has(goal.status)) {
    actions.push([text.resume, { type: "resume" }]);
  }
  actions.push([text.clear, { type: "clear" }]);
  return (
    <section aria-label={text.title} className="session-goal">
      <div className="session-goal-heading">
        <strong>{text.title}</strong>
        <span className={`session-goal-status is-${goal.status}${stopped ? " is-stopped" : ""}`}>{stopped ? text.stopped : text.status[goal.status]}</span>
        {percent !== undefined && <small>{text.percent(percent)}</small>}
        {goal.tokensUsed !== undefined && <small>{text.spent(goal.tokensUsed, goal.timeUsedSeconds ?? 0)}</small>}
        <span className="session-goal-actions">
          {editable && draft === undefined && <button className="button ghost compact" disabled={!connected || Boolean(pending)} onClick={() => setDraft(goal.objective)} type="button">{text.edit}</button>}
          {actions.map(([label, action]) => (
            <button className="button ghost compact" disabled={!connected || Boolean(pending)} key={action.type} onClick={() => void act(action)} type="button">
              {pending === action.type ? text.requesting : label}
            </button>
          ))}
        </span>
      </div>
      {percent !== undefined && (
        <div aria-label={text.progress} aria-valuemax={100} aria-valuemin={0} aria-valuenow={percent} className="session-goal-progress" role="progressbar">
          <span style={{ width: `${percent}%` }} />
        </div>
      )}
      {draft === undefined
        ? <p className="session-goal-objective" title={goal.objective}>{goal.objective}</p>
        : <div className="session-goal-edit">
          <textarea aria-label={text.objective} autoFocus onChange={(event) => setDraft(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape") { event.preventDefault(); setDraft(undefined); }
              if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) { event.preventDefault(); void saveEdit(); }
            }} rows={2} value={draft} />
          <span>
            <button className="button ghost compact" disabled={Boolean(pending)} onClick={() => setDraft(undefined)} type="button">{text.cancel}</button>
            <button className="button primary compact" disabled={!connected || Boolean(pending) || !draft.trim()} onClick={() => void saveEdit()} type="button">{pending === "edit" ? text.requesting : text.save}</button>
          </span>
        </div>}
      {(goal.currentWork || goal.nextWork) && (
        <dl className="session-goal-work">
          {goal.currentWork && <div><dt>{text.now}</dt><dd>{goal.currentWork}</dd></div>}
          {goal.nextWork && <div><dt>{text.next}</dt><dd>{goal.nextWork}</dd></div>}
        </dl>
      )}
    </section>
  );
}
