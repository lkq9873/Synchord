import { useEffect, useState } from "react";

import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { ProjectWorktreeSetup } from "./generated/ProjectWorktreeSetup";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";
import { useUiText } from "./locale";

/** The timeouts offered, in minutes; agentd takes 1 s to 30 min. */
const TIMEOUTS = [1, 5, 10, 30];

/**
 * What a project gives its new managed worktrees: the ignored files its
 * repository's `.worktreeinclude` names, read from the repository and only
 * shown here, and a setup command of the person's, run in each new worktree
 * once they turn it on. Turning it on is confirmed with the command shown
 * whole, as it runs as the person; a changed command is off again until then.
 */
export function ProjectWorktrees({ workspacePath, value, onChange, disabled }: {
  workspacePath: string;
  value: ProjectWorktreeSetup;
  onChange: (value: ProjectWorktreeSetup) => void;
  disabled: boolean;
}) {
  const text = useUiText().projectWorktrees;
  const common = useUiText().common;
  const [repository, setRepository] = useState<ListManagedWorktreesResponse | null>();
  const [confirming, setConfirming] = useState<ProjectWorktreeSetup>();
  useEffect(() => {
    let current = true;
    callAgentd<ListManagedWorktreesResponse>("git.worktree.list", { workspacePath })
      .then((state) => { if (current) setRepository(state); }, () => { if (current) setRepository(null); });
    return () => { current = false; };
  }, [workspacePath]);
  const minutes = Math.max(1, Math.round((value.timeoutSeconds ?? 300) / 60));
  // Turning it on asks first; Escape answers no.
  const ask = (next: ProjectWorktreeSetup) => next.enabled && next.command?.trim() ? setConfirming(next) : onChange(next);
  const decline = () => { if (confirming) onChange({ ...confirming, enabled: false }); setConfirming(undefined); };
  const confirmRef = useModalBehavior(Boolean(confirming), decline);

  return <section className="project-worktrees" aria-label={text.title}>
    <span className="project-folders-label">{text.title}</span>
    {repository === null ? <p className="rewind-note">{text.notRepository}</p>
      : repository && (repository.worktreeincludeError
        ? <p className="project-worktrees-include is-error" role="alert">{text.includeError(repository.worktreeincludeError)}</p>
        : (repository.worktreeincludeRules ?? []).length > 0
          ? <div className="project-worktrees-include"><small>{text.includeRules(repository.worktreeincludeRules.length)}</small>
            {(repository.worktreeincludePaths ?? []).length > 0 ? <ul>{repository.worktreeincludePaths.map((path) => <li key={path}>{path}</li>)}</ul> : <small>{text.includeNothingMatched}</small>}</div>
          : <p className="project-worktrees-include"><small>{text.includeNone}</small></p>)}
    <label className="compact-field project-setup-field">
      <span>{text.setup}</span>
      {/* A changed command is off until it is turned on again, and asked about. */}
      <textarea disabled={disabled} onChange={(event) => onChange({ ...value, command: event.target.value, enabled: false })}
        placeholder={text.setupPlaceholder} rows={2} spellCheck={false} value={value.command ?? ""} />
    </label>
    <div className="project-setup-row">
      <label className="project-setup-timeout"><span>{text.timeout}</span>
        <select disabled={disabled} onChange={(event) => onChange({ ...value, timeoutSeconds: Number(event.target.value) * 60 })} value={TIMEOUTS.includes(minutes) ? minutes : 5}>
          {TIMEOUTS.map((count) => <option key={count} value={count}>{text.minutes(count)}</option>)}
        </select>
      </label>
      <label className="project-setup-enabled">
        <input checked={value.enabled} disabled={disabled || !value.command?.trim()} onChange={(event) => ask({ ...value, enabled: event.target.checked })} type="checkbox" />
        <span>{text.enabled}</span>
      </label>
    </div>
    <p className="rewind-note">{text.note}</p>
    {confirming && <div aria-label={text.confirmTitle} aria-modal="true" className="git-confirm" ref={confirmRef} role="alertdialog" tabIndex={-1}><div>
      <strong>{text.confirmTitle}</strong>
      <p>{text.confirmBody}</p>
      <pre className="worktree-setup-output">{confirming.command}</pre>
      <small>{text.timeout} {text.minutes(Math.max(1, Math.round((confirming.timeoutSeconds ?? 300) / 60)))}</small>
      <div>
        <button onClick={decline} type="button">{common.cancel}</button>
        <button className="primary" onClick={() => { onChange(confirming); setConfirming(undefined); }} type="button">{text.confirm}</button>
      </div>
    </div></div>}
  </section>;
}
