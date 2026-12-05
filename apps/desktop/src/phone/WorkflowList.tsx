import { useState } from "react";

import { useLocale, useUiText } from "../locale";
import type { PhoneCatalog, PhoneWorkflowState, PhoneWorkflowSummary } from "../phoneContract";
import { CommandId, type Gateway, PhoneRpcError, RPC_ERRORS, refusalIn } from "./gateway";

/** The runs still under way; one finished or stopped is the desktop's to look back on. */
export function openRuns(workflows: PhoneWorkflowState | undefined): PhoneWorkflowSummary[] {
  return (workflows?.runs ?? []).filter((run) => run.status !== "completed" && run.status !== "stopped");
}

/**
 * The desktop's sequential workflows still under way: where
 * each stands, the conversation its step is in, and Stop while the desktop
 * says it can be stopped. They are run by the desktop's window and each step
 * is sent there, so this only follows them, and is as current as that
 * window's last word.
 */
export function WorkflowList({ workflows, catalog, operations, gateway, onOpen }: {
  workflows: PhoneWorkflowState;
  catalog: PhoneCatalog | null | undefined;
  /** The computer takes this phone's actions. */
  operations: boolean;
  gateway: Pick<Gateway, "rpc">;
  onOpen: (sessionId: string) => void;
}) {
  const text = useUiText();
  const locale = useLocale();
  const words = text.phone.workflows;
  const [stopping, setStopping] = useState<string>();
  const [failed, setFailed] = useState<{ runId: string; words: string }>();
  const [command] = useState(() => new CommandId());
  const runs = openRuns(workflows);
  if (runs.length === 0) return null;

  async function stop(run: PhoneWorkflowSummary) {
    setStopping(run.id);
    setFailed(undefined);
    try {
      // With the revision it was seen at: the computer refuses a stop of a run that changed since.
      await command.run(gateway, "workflow.stop", { runId: run.id, workflowRevision: workflows.revision });
    } catch (cause) {
      const changed = cause instanceof PhoneRpcError && cause.code === RPC_ERRORS.workflowUnavailable;
      setFailed({ runId: run.id, words: changed ? words.changed : refusalIn(locale, cause, text.phone.session.outcomeUnknown) });
    } finally {
      setStopping(undefined);
    }
  }

  return (
    <section aria-label={words.title} className="phone-workflows">
      <h2>{words.title}</h2>
      <p className="phone-muted">{workflows.observing ? words.hint : words.unobserved}</p>
      <ul>{runs.map((run) => {
        const step = run.steps[run.currentStepIndex];
        const session = step && catalog?.sessions.find((item) => item.sessionId === step.sessionId);
        const role = step?.role === "implement" ? text.sequential.implement : step?.role === "review" ? text.sequential.review : text.sequential.revise;
        return (
          <li key={run.id}>
            <div className="phone-workflow">
              <button className="phone-workflow-open" disabled={!session} onClick={() => step && onOpen(step.sessionId)} type="button">
                <strong>{run.name}</strong>
                {step && <small>{words.step(run.currentStepIndex + 1, run.steps.length)} · {role} · {text.daily.stepStates[step.status]}</small>}
                {session && <small>{session.title || text.phone.list.untitled}</small>}
              </button>
              {run.canStop && operations && <button className="button secondary compact" disabled={stopping !== undefined} onClick={() => void stop(run)} type="button">{words.stop}</button>}
            </div>
            {failed?.runId === run.id && <p className="phone-error" role="alert">{failed.words}</p>}
          </li>
        );
      })}</ul>
    </section>
  );
}
