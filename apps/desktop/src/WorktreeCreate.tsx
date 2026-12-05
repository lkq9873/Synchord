import { useState } from "react";

import type { CreateManagedWorktreeResponse } from "./generated/CreateManagedWorktreeResponse";
import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { ManagedWorktreeSource } from "./generated/ManagedWorktreeSource";
import type { SetupManagedWorktreeParams } from "./generated/SetupManagedWorktreeParams";
import type { SetupManagedWorktreeResponse } from "./generated/SetupManagedWorktreeResponse";
import { shortCommit } from "./conversationPlace";
import { callAgentd } from "./rpc";
import { useUiText } from "./locale";

/** Paths shown under each group before "N more". */
const SHOWN_PATHS = 6;

/**
 * A new managed worktree, from the commit or with the checkout's current
 * changes, what goes with it said before it is made: the changes by
 * kind, the ignored files `.worktreeinclude` names, and the project's setup
 * command that runs after. The result says what was carried and how the
 * setup went; a failed setup keeps the worktree, to be opened or run again.
 */
export function WorktreeCreate({ state, onCreated, onOpen, onEditProject }: {
  state: ListManagedWorktreesResponse;
  onCreated: () => void;
  onOpen: (path: string) => void;
  onEditProject?: () => void;
}) {
  const text = useUiText().worktreeNew;
  const changes = state.stagedPaths.length + state.unstagedPaths.length + state.untrackedPaths.length;
  const [branch, setBranch] = useState("");
  const [source, setSource] = useState<ManagedWorktreeSource>("ref");
  const [working, setWorking] = useState(false);
  const [failure, setFailure] = useState<string>();
  const [created, setCreated] = useState<CreateManagedWorktreeResponse>();
  const [retrying, setRetrying] = useState(false);
  const setup = state.worktreeSetup?.enabled ? state.worktreeSetup : undefined;
  const minutes = Math.max(1, Math.round((setup?.timeoutSeconds ?? 300) / 60));
  const refused = Boolean(state.worktreeincludeError);

  async function create() {
    setWorking(true); setFailure(undefined); setCreated(undefined);
    try {
      const response = await callAgentd<CreateManagedWorktreeResponse>("git.worktree.create", {
        workspacePath: state.repositoryPath, expectedRepositoryRevision: state.repositoryRevision, branch: branch.trim(), source,
      });
      setCreated(response); setBranch(""); setSource("ref");
      onCreated();
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : String(cause));
    } finally { setWorking(false); }
  }

  async function retrySetup() {
    if (!created) return;
    setRetrying(true); setFailure(undefined);
    try {
      const result = await callAgentd<SetupManagedWorktreeResponse>("git.worktree.setup", { id: created.worktree.id } satisfies SetupManagedWorktreeParams);
      setCreated({ ...created, worktree: result.worktree, setup: result.setup });
      onCreated();
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : String(cause));
    } finally { setRetrying(false); }
  }

  return <section className="worktree-new" aria-label={text.title}>
    <strong className="worktree-new-title">{text.title}</strong>
    <label className="worktree-field"><span>{text.branch}</span>
      <input disabled={working} onChange={(event) => setBranch(event.target.value)} placeholder="synchord/my-task" spellCheck={false} value={branch} />
    </label>
    <fieldset className="worktree-from" disabled={working}>
      <legend>{text.from}</legend>
      <label className={`worktree-option${source === "ref" ? " is-selected" : ""}`}>
        <input checked={source === "ref"} name="worktree-from" onChange={() => setSource("ref")} type="radio" />
        <span><strong>{text.fromCommit(state.workspaceHead ? shortCommit(state.workspaceHead) : "HEAD")}</strong><small>{text.fromCommitNote}</small></span>
      </label>
      <label className={`worktree-option${source === "current_changes" ? " is-selected" : ""}`}>
        <input checked={source === "current_changes"} disabled={changes === 0} name="worktree-from" onChange={() => setSource("current_changes")} type="radio" />
        <span><strong>{text.fromChanges}</strong><small>{changes ? text.fromChangesNote(changes) : text.noChanges}</small></span>
      </label>
    </fieldset>
    {source === "current_changes" && <div className="worktree-carried">
      <PathGroup label={text.staged} paths={state.stagedPaths} />
      <PathGroup label={text.unstaged} paths={state.unstagedPaths} />
      <PathGroup label={text.untracked} paths={state.untrackedPaths} />
    </div>}
    {state.worktreeincludeError
      ? <p className="worktree-include is-error" role="alert">{text.includeError(state.worktreeincludeError)}</p>
      : state.worktreeincludePaths.length > 0
        ? <div className="worktree-include"><small>{text.include(state.worktreeincludePaths.length)}</small><PathGroup paths={state.worktreeincludePaths} /></div>
        : <p className="worktree-include"><small>{text.includeNone}</small></p>}
    <p className="worktree-setup-line">
      {setup?.command
        ? <><small>{text.setupWill}</small> <code>{setup.command}</code> <small>· {text.upTo(minutes)}</small></>
        : <><small>{text.setupNone}</small>{onEditProject && <> · <button className="text-button" onClick={onEditProject} type="button">{text.setupEdit}</button></>}</>}
    </p>
    <div className="worktree-new-actions">
      <button className="button primary" disabled={working || refused || !branch.trim()} onClick={() => void create()} type="button">
        {working ? (setup ? text.creatingWithSetup : text.creating) : text.create}
      </button>
    </div>
    {failure && <p className="worktree-failure" role="alert">{failure}</p>}
    {created && <CreatedResult created={created} onOpen={onOpen} onRetry={retrySetup} retrying={retrying} />}
  </section>;
}

function PathGroup({ label, paths }: { label?: string; paths: readonly string[] }) {
  const text = useUiText().worktreeNew;
  if (paths.length === 0) return null;
  return <div className="worktree-path-group">
    {label && <small>{label} · {paths.length}</small>}
    <ul>{paths.slice(0, SHOWN_PATHS).map((path) => <li key={path}>{path}</li>)}
      {paths.length > SHOWN_PATHS && <li className="is-more">{text.more(paths.length - SHOWN_PATHS)}</li>}</ul>
  </div>;
}

function CreatedResult({ created, onOpen, onRetry, retrying }: { created: CreateManagedWorktreeResponse; onOpen: (path: string) => void; onRetry: () => void; retrying: boolean }) {
  const text = useUiText().worktreeNew;
  const setup = created.setup;
  const seconds = setup ? Math.max(1, Math.round(setup.elapsedMs / 1000)) : 0;
  const failed = setup && setup.status !== "passed";
  const tail = setup ? (setup.stderrTail.trim() || setup.stdoutTail.trim()) : "";
  return <div className={`worktree-created${failed ? " is-failed" : ""}`} role="status">
    <p>{text.created(created.worktree.branch, created.carriedPaths.length)}
      {setup && <> {setup.status === "passed" ? text.setupPassed(seconds) : setup.status === "timed_out" ? text.setupTimedOut(seconds) : text.setupFailed(setup.exitCode, seconds)}</>}</p>
    {failed && <>
      <small>{text.setupKept}</small>
      {tail && <pre className="worktree-setup-output">{tail}</pre>}
      {setup.outputTruncated && <small>{text.outputCut}</small>}
    </>}
    <div className="worktree-new-actions">
      {failed && <button disabled={retrying} onClick={onRetry} type="button">{retrying ? text.settingUp : text.retrySetup}</button>}
      <button className={failed ? undefined : "button primary"} onClick={() => onOpen(created.worktree.workspacePath)} type="button">{text.open}</button>
    </div>
  </div>;
}
