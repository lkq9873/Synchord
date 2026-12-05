import { useMemo, useState } from "react";

import type { CancelTurnResponse } from "./generated/CancelTurnResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { StartTurnResponse } from "./generated/StartTurnResponse";
import { callAgentd } from "./rpc";
import {
  readNamedWorkflows,
  writeNamedWorkflows,
  type NamedWorkflow,
} from "./namedWorkflows";
import { useModalBehavior } from "./modalBehavior";
import {
  eligibleFanoutSessions,
  type FanoutActivity,
} from "./fanoutEligibility";
import { useUiText } from "./locale";
import { workspaceDisplayName } from "./workspacePaths";

type TargetState = {
  session: DurableSession;
  state: "pending" | "starting" | "running" | "failed" | "cancelled";
  turnId?: string;
  error?: string;
};

export function FanoutDialog({
  activity,
  liveSessionIds,
  onAlign,
  onClose,
  onSent,
  prepare,
  prompt,
  sessions,
}: {
  activity: Record<string, FanoutActivity>;
  liveSessionIds: Set<string>;
  onAlign: (sessionIds: string[]) => void;
  onClose: () => void;
  onSent: () => void;
  /** Start a target's Agent when it is not running. */
  prepare: (sessionId: string) => Promise<boolean>;
  prompt: string;
  sessions: DurableSession[];
}) {
  const uiText = useUiText();
  const eligible = useMemo(
    () => eligibleFanoutSessions(sessions, liveSessionIds, activity),
    [activity, liveSessionIds, sessions],
  );
  const [selected, setSelected] = useState(() => new Set<string>());
  const [targets, setTargets] = useState<TargetState[]>();
  const [reviewedPrompt] = useState(prompt.trim());
  const [workflows, setWorkflows] =
    useState<NamedWorkflow[]>(readNamedWorkflows);
  const [workflowName, setWorkflowName] = useState("");
  const dialogRef = useModalBehavior(true, onClose);
  const selectedSessions = eligible.filter((session) =>
    selected.has(session.sessionId),
  );
  const duplicatePaths = new Set(
    selectedSessions
      .filter(
        (session, index) =>
          selectedSessions.findIndex(
            (other) => other.workspacePath === session.workspacePath,
          ) !== index,
      )
      .map((session) => session.workspacePath),
  );

  async function start() {
    const initial = selectedSessions.map((session): TargetState => ({
      session,
      state: "starting",
    }));
    setTargets(initial);
    const results = await Promise.all(initial.map(startTarget));
    const startedCount = results.filter(Boolean).length;
    if (startedCount > 0) onSent();
  }

  async function startTarget(target: TargetState): Promise<boolean> {
    setTargets((current) =>
      current?.map((item) =>
        item.session.sessionId === target.session.sessionId
          ? { ...item, state: "starting", error: undefined }
          : item,
      ),
    );
    try {
      if (!(await prepare(target.session.sessionId))) throw new Error(uiText.composer.agentDidNotStart);
      const result = await callAgentd<StartTurnResponse>("turn.start", {
        sessionId: target.session.sessionId,
        prompt: reviewedPrompt,
        attachments: [],
      });
      setTargets((current) =>
        current?.map((item) =>
          item.session.sessionId === target.session.sessionId
            ? { ...item, state: "running", turnId: result.turnId }
            : item,
        ),
      );
      return true;
    } catch (cause) {
      setTargets((current) =>
        current?.map((item) =>
          item.session.sessionId === target.session.sessionId
            ? {
                ...item,
                state: "failed",
                error: cause instanceof Error ? cause.message : String(cause),
              }
            : item,
        ),
      );
      return false;
    }
  }

  async function cancel(target: TargetState) {
    if (!target.turnId) return;
    try {
      const result = await callAgentd<CancelTurnResponse>("turn.cancel", {
        sessionId: target.session.sessionId,
        turnId: target.turnId,
      });
      if (result.cancelled)
        setTargets((current) =>
          current?.map((item) =>
            item.session.sessionId === target.session.sessionId
              ? { ...item, state: "cancelled" }
              : item,
          ),
        );
    } catch (cause) {
      setTargets((current) =>
        current?.map((item) =>
          item.session.sessionId === target.session.sessionId
            ? {
                ...item,
                error: cause instanceof Error ? cause.message : String(cause),
              }
            : item,
        ),
      );
    }
  }

  function saveWorkflow() {
    if (!workflowName.trim() || selectedSessions.length < 2) return;
    const next = [
      ...workflows,
      {
        id: crypto.randomUUID(),
        name: workflowName.trim(),
        agentSessionIds: selectedSessions.map((session) => session.sessionId),
      },
    ];
    if (writeNamedWorkflows(next)) {
      setWorkflows(next);
      setWorkflowName("");
    }
  }

  return (
    <div className="dialog-backdrop" role="presentation">
      <div
        aria-modal="true"
        className="fanout-dialog"
        ref={dialogRef}
        role="dialog"
        tabIndex={-1}
      >
        <span className="kicker">{uiText.fanout.kicker}</span>
        <h2>{uiText.fanout.title}</h2>
        <p className="fanout-prompt">{reviewedPrompt}</p>
        {!targets ? (
          <>
            <div className="fanout-targets">
              {eligible.map((session) => (
                <label key={session.sessionId}>
                  <input
                    checked={selected.has(session.sessionId)}
                    onChange={(event) =>
                      setSelected((current) => {
                        const next = new Set(current);
                        if (event.target.checked) next.add(session.sessionId);
                        else next.delete(session.sessionId);
                        return next;
                      })
                    }
                    type="checkbox"
                  />
                  <span>
                    <strong>
                      {session.agent} ·{" "}
                      {session.title || workspaceDisplayName(session.workspacePath)}
                    </strong>
                    <small>{session.workspacePath}</small>
                  </span>
                </label>
              ))}
            </div>
            {workflows.length > 0 && (
              <div className="named-workflow-list">
                <strong>{uiText.fanout.saved}</strong>
                {workflows.map((workflow) => (
                  <span key={workflow.id}>
                    <button
                      onClick={() =>
                        setSelected(
                          new Set(
                            workflow.agentSessionIds.filter((id) =>
                              eligible.some(
                                (session) => session.sessionId === id,
                              ),
                            ),
                          ),
                        )
                      }
                      type="button"
                    >
                      {workflow.name}
                    </button>
                    <button
                      aria-label={uiText.fanout.deleteNamed(workflow.name)}
                      onClick={() => {
                        const next = workflows.filter(
                          (item) => item.id !== workflow.id,
                        );
                        if (writeNamedWorkflows(next)) setWorkflows(next);
                      }}
                      type="button"
                    >
                      ×
                    </button>
                  </span>
                ))}
              </div>
            )}
            {eligible.length < 2 && (
              <p className="error">{uiText.fanout.needSessions}</p>
            )}
            {duplicatePaths.size > 0 && (
              <p className="error">{uiText.fanout.duplicatePaths}</p>
            )}
            <div className="fanout-impact">
              <strong>{uiText.fanout.impact}</strong>
              <span>{uiText.fanout.impactCount(selectedSessions.length)}</span>
              <small>{uiText.fanout.quotaWarning}</small>
            </div>
            <div className="named-workflow-save">
              <input
                aria-label={uiText.fanout.workflowName}
                onChange={(event) => setWorkflowName(event.target.value)}
                placeholder={uiText.fanout.workflowPlaceholder}
                value={workflowName}
              />
              <button
                disabled={
                  !workflowName.trim() ||
                  selectedSessions.length < 2 ||
                  duplicatePaths.size > 0
                }
                onClick={saveWorkflow}
                type="button"
              >
                {uiText.fanout.saveWorkflow}
              </button>
            </div>
            <div className="dialog-actions">
              <button onClick={onClose} type="button">
                {uiText.common.cancel}
              </button>
              <button
                disabled={
                  selectedSessions.length < 2 ||
                  duplicatePaths.size > 0 ||
                  !reviewedPrompt
                }
                onClick={() => void start()}
                type="button"
              >
                {uiText.fanout.confirmSend}
              </button>
            </div>
          </>
        ) : (
          <>
            <div className="fanout-results">
              {targets.map((target) => {
                const liveState = activity[target.session.sessionId];
                const displayState =
                  target.state === "failed" ||
                  target.state === "cancelled" ||
                  target.state === "starting"
                    ? target.state
                    : liveState === "waiting_approval"
                      ? "waiting approval"
                      : liveState === "running" || !liveState
                        ? "running"
                        : liveState === "exited"
                          ? "process exited"
                          : "completed";
                return (
                  <div key={target.session.sessionId}>
                    <span>
                      <strong>{target.session.agent}</strong>
                      <small>{target.session.workspacePath}</small>
                    </span>
                    <b>{displayState}</b>
                    {target.turnId &&
                      (liveState === "running" ||
                        liveState === "waiting_approval" ||
                        !liveState) && (
                        <button
                          onClick={() => void cancel(target)}
                          type="button"
                        >
                          Cancel this turn
                        </button>
                      )}
                    {target.state === "failed" && (
                      <button
                        onClick={() => void startTarget(target)}
                        type="button"
                      >
                        Retry this target
                      </button>
                    )}
                    {target.error && <p>{target.error}</p>}
                  </div>
                );
              })}
            </div>
            <p>{uiText.fanout.ownership}</p>
            <div className="dialog-actions">
              <button onClick={onClose} type="button">
                {uiText.common.close}
              </button>
              <button onClick={() => onAlign(targets.map((target) => target.session.sessionId))} type="button">
                {uiText.fanout.alignResults}
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
