import { useEffect, useMemo, useRef, useState } from "react";

import type { DurableSession } from "./generated/DurableSession";
import { useModalBehavior } from "./modalBehavior";
import { useUiText } from "./locale";
import { Icon } from "./Icon";
import {
  implementReviewReviseRecipe,
  readSequentialRecipes,
  writeSequentialRecipes,
  type SequentialRecipe,
} from "./sequentialRecipes";
import {
  beginSequentialStep,
  bindPreparedPrompt,
  cancelSequentialStep,
  currentSequentialStep,
  retrySequentialStep,
  revalidateCurrentStep,
  sequentialPromptSource,
  sharedWorkspaceWarning,
  skipSequentialStep,
  startSequentialRun,
  stopSequentialRun,
  type SequentialActivity,
  type SequentialRun,
} from "./sequentialWorkflow";

export function SequentialWorkflowDialog({
  activity,
  defaultSessionId,
  sessionLabel,
  liveSessionIds,
  onAlign,
  onCancelTurn,
  onClose,
  onRunChange,
  onSendStep,
  run,
  sessions,
  taskPrompt,
}: {
  activity: Record<string, SequentialActivity>;
  defaultSessionId?: string;
  sessionLabel?: (session: DurableSession) => string;
  liveSessionIds: Set<string>;
  onAlign: () => void;
  onCancelTurn: (sessionId: string, turnId: string) => Promise<boolean>;
  onClose: () => void;
  onRunChange: (run: SequentialRun | undefined) => void;
  onSendStep: (sessionId: string, prompt: string) => Promise<string | undefined>;
  run?: SequentialRun;
  sessions: DurableSession[];
  taskPrompt: string;
}) {
  const uiText = useUiText();
  const dialogRef = useModalBehavior(true, onClose);
  const [recipes, setRecipes] = useState(readSequentialRecipes);
  const [name, setName] = useState(run?.recipeName ?? uiText.daily.workflow);
  const [implementId, setImplementId] = useState(run?.steps.find((step) => step.role === "implement")?.sessionId ?? defaultSessionId ?? "");
  const [reviewId, setReviewId] = useState(run?.steps.find((step) => step.role === "review")?.sessionId ?? "");
  const [reviseId, setReviseId] = useState(run?.steps.find((step) => step.role === "revise")?.sessionId ?? "");
  const [prompt, setPrompt] = useState(run?.preparedPrompt ?? taskPrompt);
  const [error, setError] = useState<string>();
  const [sending, setSending] = useState(false);
  const sessionViews = useMemo(
    () => sessions.map((session) => ({ sessionId: session.sessionId, workspacePath: session.workspacePath })),
    [sessions],
  );
  const current = run ? currentSequentialStep(run) : undefined;
  const warning = run ? sharedWorkspaceWarning(run, (path, roles) => uiText.daily.sharedWorkflow(path, roles.map((role) => roleLabel(role, uiText)).join(" → "))) : undefined;
  const promptStepRef = useRef(`${run?.id}:${run?.preparedStepId}`);
  const boundPromptRef = useRef(run?.preparedPrompt);
  // Follow externally prepared steps. An echo of our own trimmed binding must
  // not erase the space/newline the user is currently typing in the editor.
  useEffect(() => {
    if (!run) return;
    const step = `${run.id}:${run.preparedStepId}`;
    if (promptStepRef.current !== step || boundPromptRef.current !== run.preparedPrompt) setPrompt(run.preparedPrompt ?? "");
    promptStepRef.current = step;
    boundPromptRef.current = run.preparedPrompt;
  }, [run?.id, run?.preparedStepId, run?.preparedPrompt]);

  function persistRecipe(recipe: SequentialRecipe) {
    const next = [...recipes.filter((item) => item.id !== recipe.id), recipe];
    if (!writeSequentialRecipes(next)) {
      setError(uiText.sequential.saveFailed);
      return;
    }
    setRecipes(next);
    setError(undefined);
  }

  function saveRecipe() {
    if (!implementId || !reviewId) {
      setError(uiText.sequential.needSessions);
      return;
    }
    persistRecipe(implementReviewReviseRecipe(name, implementId, reviewId, reviseId || implementId));
  }

  function startInspectable() {
    if (!implementId || !reviewId) {
      setError(uiText.sequential.needSessions);
      return;
    }
    const recipe = implementReviewReviseRecipe(name, implementId, reviewId, reviseId || implementId);
    const result = startSequentialRun(recipe, prompt, sessionViews, liveSessionIds, activity);
    if ("error" in result) {
      setError(result.error.message);
      return;
    }
    setError(undefined);
    setPrompt(result.run.preparedPrompt ?? prompt);
    onRunChange(result.run);
  }

  function apply(next: SequentialRun) {
    setError(undefined);
    setPrompt(next.preparedPrompt ?? "");
    onRunChange(next);
  }

  function inspectPrompt(nextPrompt: string) {
    setPrompt(nextPrompt);
    if (!run) return;
    const next = bindPreparedPrompt(run, nextPrompt);
    boundPromptRef.current = next.preparedPrompt;
    onRunChange(next);
  }

  async function sendCurrent() {
    if (!run || !current || sending) return;
    const gate = revalidateCurrentStep(run, sessionViews, liveSessionIds, activity);
    if (gate.error) {
      setError(gate.error.message);
      onRunChange(gate.run);
      return;
    }
    const inspected = bindPreparedPrompt(gate.run, prompt);
    if (!inspected.preparedPrompt?.trim() || currentSequentialStep(inspected)?.status !== "ready_to_send") {
      setError(currentSequentialStep(inspected)?.error ?? uiText.sequential.inspectFirst);
      onRunChange(inspected);
      return;
    }
    setSending(true);
    try {
      const turnId = await onSendStep(current.sessionId, inspected.preparedPrompt);
      if (!turnId) {
        setError(uiText.sequential.sendFailed);
        onRunChange(inspected);
        return;
      }
      apply(beginSequentialStep(inspected, turnId));
    } finally {
      setSending(false);
    }
  }

  async function cancelCurrent() {
    if (!run || !current) return;
    if (current.status === "running" && current.turnId) {
      const cancelled = await onCancelTurn(current.sessionId, current.turnId);
      if (!cancelled) {
        setError(uiText.sequential.cancelFailed);
        return;
      }
    }
    apply(cancelSequentialStep(run));
  }

  return (
    <div className="dialog-backdrop" role="presentation">
      <div aria-modal="true" aria-labelledby="sequential-title" className="sequential-dialog daily-sequential" ref={dialogRef} role="dialog" tabIndex={-1}>
        <header className="daily-dialog-heading"><div><span className="kicker">{uiText.daily.collaboration}</span><h2 id="sequential-title">{uiText.daily.workflow}</h2><p>{uiText.daily.workflowIntro}</p></div><button className="icon-button" type="button" aria-label={uiText.common.close} onClick={onClose}><Icon name="close" size={16} /></button></header>
        <div className="daily-dialog-body">
        {!run && (
          <>
            <div className="sequential-session-picks">
              <SessionPick label={uiText.sequential.implement} onChange={setImplementId} sessions={sessions} sessionLabel={sessionLabel} value={implementId} />
              <SessionPick label={uiText.sequential.review} onChange={setReviewId} sessions={sessions} sessionLabel={sessionLabel} value={reviewId} />
              <SessionPick label={uiText.sequential.revise} onChange={setReviseId} sessions={sessions} sessionLabel={sessionLabel} emptyLabel={uiText.daily.sameImplement} value={reviseId} />
            </div>
            <details className="workflow-library"><summary>{uiText.daily.workflowOptions}</summary>
            <label className="compact-field"><span>{uiText.daily.workflowName}</span><input onChange={(event) => setName(event.target.value)} value={name} /></label>
            <button className="button secondary compact" onClick={saveRecipe} type="button">{uiText.sequential.saveRecipe}</button>
            {recipes.length > 0 && (
              <div className="named-workflow-list">
                <strong>{uiText.daily.workflowSaved}</strong>
                {recipes.map((recipe) => (
                  <span key={recipe.id}>
                    <button onClick={() => {
                      setName(recipe.name);
                      setImplementId(recipe.steps.find((step) => step.role === "implement")?.sessionId ?? "");
                      setReviewId(recipe.steps.find((step) => step.role === "review")?.sessionId ?? "");
                      setReviseId(recipe.steps.find((step) => step.role === "revise")?.sessionId ?? "");
                    }} type="button">{recipe.name}</button>
                    <button aria-label={uiText.sequential.deleteNamed(recipe.name)} onClick={() => {
                      const next = recipes.filter((item) => item.id !== recipe.id);
                      if (writeSequentialRecipes(next)) setRecipes(next);
                    }} type="button">×</button>
                  </span>
                ))}
              </div>
            )}</details>
          </>
        )}
        {run && (
          <ol className="sequential-steps">
            {run.steps.map((step, index) => {
              const session = sessions.find((item) => item.sessionId === step.sessionId);
              return (
                <li className={index === run.currentStepIndex ? "current" : undefined} key={step.id}>
                  <strong>{index + 1}. {roleLabel(step.role, uiText)}</strong>
                  <b data-status={step.status}>{uiText.daily.stepStates[step.status]}</b>
                  <small title={session?.workspacePath}>{session ? sessionLabel?.(session) ?? `${session.agent} · ${session.title || session.workspacePath}` : step.sessionId}</small>
                  {step.error && <p>{step.error}</p>}
                </li>
              );
            })}
          </ol>
        )}
        <label className="compact-field">
          <span>{run ? uiText.daily.workflowNext : uiText.sequential.taskPrompt}</span>
          <textarea disabled={sending || current?.status === "running"} onChange={(event) => inspectPrompt(event.target.value)} rows={8} value={prompt} />
        </label>
        {warning && <p className="sequential-warning">{warning}</p>}
        {error && <p className="error">{error}</p>}
        <p className="sequential-note">{uiText.daily.workflowNote}</p>
        {run && sequentialPromptSource(run) && <p className="sequential-note">{uiText.sequential.sourceNote}</p>}
        </div>
        <div className="dialog-actions daily-dialog-footer">
          <button onClick={onClose} type="button">{uiText.common.close}</button>
          {!run && <button className="button primary" disabled={!prompt.trim() || !implementId || !reviewId} onClick={startInspectable} type="button">{uiText.daily.workflowReady}</button>}
          {run && <details className="workflow-controls"><summary>{uiText.daily.workflowAdvanced}</summary><div>
          {run && current && current.status !== "running" && current.status !== "succeeded" && (
            <button disabled={sending} onClick={() => apply(skipSequentialStep(run))} type="button">{uiText.sequential.skipStep}</button>
          )}
          {run && current && (current.status === "running" || current.status === "ready_to_send") && (
            <button disabled={sending} onClick={() => void cancelCurrent()} type="button">{uiText.sequential.cancelStep}</button>
          )}
          {run && run.status !== "stopped" && run.status !== "completed" && (
            <button disabled={sending} onClick={() => apply(stopSequentialRun(run))} type="button">{uiText.sequential.stopRun}</button>
          )}
          </div></details>}
          {run && <button disabled={sending} onClick={onAlign} type="button">{uiText.sequential.alignResults}</button>}
          {run && current?.status === "ready_to_send" && (
            <button className="button primary" disabled={sending || !prompt.trim()} onClick={() => void sendCurrent()} type="button">
              {uiText.sequential.sendStep}
            </button>
          )}
          {run && current && ["failed", "cancelled", "skipped", "partial_failed", "recovery_required"].includes(current.status) && (
            <button onClick={() => {
              const result = retrySequentialStep(run, sessionViews, liveSessionIds, activity, prompt);
              setPrompt(result.run.preparedPrompt ?? prompt);
              onRunChange(result.run);
              if (result.error) setError(result.error.message);
              else setError(undefined);
            }} type="button">{uiText.sequential.retryStep}</button>
          )}
        </div>
      </div>
    </div>
  );
}

function roleLabel(role: "implement" | "review" | "revise", text: ReturnType<typeof useUiText>): string {
  if (role === "implement") return text.sequential.implement;
  if (role === "review") return text.sequential.review;
  return text.sequential.revise;
}

function SessionPick({
  label,
  onChange,
  sessions,
  value,
  sessionLabel,
  emptyLabel,
}: {
  sessionLabel?: (session: DurableSession) => string;
  emptyLabel?: string;
  label: string;
  onChange: (value: string) => void;
  sessions: DurableSession[];
  value: string;
}) {
  const uiText = useUiText();
  return (
    <label className="compact-field">
      <span>{label}</span>
      <select onChange={(event) => onChange(event.target.value)} value={value}>
        <option value="">{emptyLabel ?? uiText.sequential.chooseSession}</option>
        {sessions.map((session) => (
          <option key={session.sessionId} value={session.sessionId}>
            {sessionLabel?.(session) ?? `${session.agent} · ${session.title || session.workspacePath}`}
          </option>
        ))}
      </select>
    </label>
  );
}
