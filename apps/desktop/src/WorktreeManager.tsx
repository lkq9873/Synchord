import { useCallback, useEffect, useState } from "react";

import { DiffContent } from "./DiffContent";
import type { DurableSession } from "./generated/DurableSession";
import type { IntegrateManagedWorktreeResponse } from "./generated/IntegrateManagedWorktreeResponse";
import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { ManagedWorktree } from "./generated/ManagedWorktree";
import type { PlanManagedWorktreeIntegrationResponse } from "./generated/PlanManagedWorktreeIntegrationResponse";
import type { RemoveManagedWorktreeResponse } from "./generated/RemoveManagedWorktreeResponse";
import type { SetupManagedWorktreeParams } from "./generated/SetupManagedWorktreeParams";
import type { SetupManagedWorktreeResponse } from "./generated/SetupManagedWorktreeResponse";
import type { WorktreeArchivePreview } from "./generated/WorktreeArchivePreview";
import { shortCommit } from "./conversationPlace";
import { callAgentd } from "./rpc";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { useRelocationText } from "./relocationText";
import { useMoveReason } from "./SessionMove";
import { WorktreeCreate } from "./WorktreeCreate";

type PendingAction =
  | { kind: "remove"; worktree: ManagedWorktree }
  | { kind: "integrate"; worktree: ManagedWorktree; plan: PlanManagedWorktreeIntegrationResponse }
  // A snapshot first, then the folder goes; restoring makes it again where it was.
  | { kind: "archive"; worktree: ManagedWorktree; preview?: WorktreeArchivePreview; include: string[]; discard: string[] }
  | { kind: "restore"; worktree: ManagedWorktree };

export function WorktreeManager({
  onSelect,
  onEditProject,
  sessions,
  workspacePath,
}: {
  onSelect: (path: string) => void;
  /** The project's settings, where its setup command is written. */
  onEditProject?: () => void;
  sessions: DurableSession[];
  workspacePath: string;
}) {
  const uiText = useUiText();
  const relocation = useRelocationText();
  const reasonText = useMoveReason(sessions);
  const [notice, setNotice] = useState<string>();
  const [state, setState] = useState<ListManagedWorktreesResponse>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string>();
  const [pending, setPending] = useState<PendingAction>();
  // A kept worktree whose setup failed runs it again (`git.worktree.setup`);
  // the service refuses a second run of the same one while the first goes.
  const [settingUp, setSettingUp] = useState<string>();
  const [deleteBranch, setDeleteBranch] = useState(false);
  const closeReview = useCallback(() => {
    if (!loading) setPending(undefined);
  }, [loading]);
  const reviewRef = useModalBehavior(Boolean(pending), closeReview);

  async function runSetupAgain(worktree: ManagedWorktree) {
    setSettingUp(worktree.id);
    setError(undefined);
    try {
      await callAgentd<SetupManagedWorktreeResponse>("git.worktree.setup", { id: worktree.id } satisfies SetupManagedWorktreeParams);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSettingUp(undefined);
      void refresh();
    }
  }

  async function refresh() {
    setLoading(true);
    setError(undefined);
    try {
      setState(
        await callAgentd<ListManagedWorktreesResponse>("git.worktree.list", {
          workspacePath,
        }),
      );
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void refresh();
  }, [workspacePath]);

  async function reviewIntegration(worktree: ManagedWorktree) {
    setLoading(true);
    setError(undefined);
    try {
      const plan = await callAgentd<PlanManagedWorktreeIntegrationResponse>(
        "git.worktree.planIntegration",
        { id: worktree.id },
      );
      setPending({ kind: "integrate", worktree, plan });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setLoading(false);
    }
  }

  async function reviewArchive(worktree: ManagedWorktree, include: string[] = [], discard: string[] = []) {
    setPending((current) => ({ kind: "archive", worktree, include, discard, preview: current?.kind === "archive" && current.worktree.id === worktree.id ? current.preview : undefined }));
    setError(undefined);
    setNotice(undefined);
    try {
      const preview = await callAgentd<WorktreeArchivePreview>("git.worktree.archivePreview", { id: worktree.id, includeIgnoredPaths: include, discardIgnoredPaths: discard });
      setPending((current) => current?.kind === "archive" && current.worktree.id === worktree.id ? { ...current, preview, include, discard } : current);
    } catch (cause) {
      setPending(undefined);
      setError(reasonText(cause instanceof Error ? cause.message : String(cause)));
    }
  }

  /** Finishing what an archive or a restore left undone needs no second review. */
  async function resume(worktree: ManagedWorktree) {
    if (!worktree.archive) return;
    setLoading(true);
    setError(undefined);
    try {
      if (worktree.archive.phase === "restoring") await callAgentd("git.worktree.restore", { id: worktree.id, expectedRevision: worktree.archive.revision });
      else await callAgentd("git.worktree.archive", { id: worktree.id, expectedRevision: worktree.archive.revision, includeIgnoredPaths: [], discardIgnoredPaths: [] });
    } catch (cause) {
      setError(reasonText(cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setLoading(false);
      void refresh();
    }
  }

  async function runPending(removeAfterMerge = false) {
    if (!state || !pending) return;
    setLoading(true);
    setError(undefined);
    try {
      if (pending.kind === "archive" || pending.kind === "restore") {
        const archive = pending.worktree.archive;
        if (pending.kind === "archive" && pending.preview) {
          await callAgentd("git.worktree.archive", { id: pending.worktree.id, expectedRevision: pending.preview.revision, includeIgnoredPaths: pending.include, discardIgnoredPaths: pending.discard });
          setNotice(relocation.archived(pending.worktree.branch));
        } else if (pending.kind === "restore" && archive) {
          await callAgentd("git.worktree.restore", { id: pending.worktree.id, expectedRevision: archive.revision });
          setNotice(relocation.restored(pending.worktree.branch));
        }
      } else if (pending.kind === "remove") {
        const response = await callAgentd<RemoveManagedWorktreeResponse>(
          "git.worktree.remove",
          {
            id: pending.worktree.id,
            expectedRevision: pending.worktree.revision,
            deleteBranch,
          },
        );
        if (!response.removed)
          setError(response.cleanupError ?? uiText.worktrees.cleanupRetained);
      } else {
        const response = await callAgentd<IntegrateManagedWorktreeResponse>(
          "git.worktree.integrate",
          {
            id: pending.worktree.id,
            expectedRepositoryRevision: pending.plan.repositoryRevision,
            expectedWorktreeRevision: pending.plan.worktreeRevision,
            removeAfterMerge,
          },
        );
        if (response.cleanupError) setError(response.cleanupError);
      }
      setPending(undefined);
      setDeleteBranch(false);
      await refresh();
    } catch (cause) {
      setError(reasonText(cause instanceof Error ? cause.message : String(cause)));
      await refresh();
    } finally {
      setLoading(false);
    }
  }

  const active = state?.worktrees.filter((worktree) => !worktree.archive) ?? [];
  const archived = state?.worktrees.filter((worktree) => worktree.archive) ?? [];

  return (
    <section className="worktree-manager">
      {/* The dialog's head names the repository; this line says how it stands. */}
      <div className="worktree-heading">
        <small>{state ? (state.repositoryDirty ? uiText.worktrees.sourceDirty : uiText.worktrees.sourceClean) : ""}</small>
        <button disabled={loading} onClick={() => void refresh()} type="button">
          {uiText.worktrees.refresh}
        </button>
      </div>
      {state && state.repositoryPath === workspacePath && <WorktreeCreate onCreated={() => void refresh()} onEditProject={onEditProject} onOpen={onSelect} state={state} />}
      {state && state.repositoryPath !== workspacePath && (
        <small className="worktree-primary-note">
          {uiText.worktrees.primaryNote(state.repositoryPath)}
        </small>
      )}
      {active.map((worktree) => {
        // Git refused to read it -- Windows Git a WSL folder's worktree as of
        // dubious ownership (Codex's round) -- so its state is
        // unknown, not clean, and what would run Git on it waits, said as Changes says it, with Git's own line to add.
        const refused = worktree.statusError;
        const held = refused ? uiText.worktrees.trustFirst : undefined;
        return (
        <div className="worktree-row" key={worktree.id}>
          <button
            onClick={() => onSelect(worktree.workspacePath)}
            title={worktree.workspacePath}
            type="button"
          >
            <strong>{worktree.branch}</strong>
            <small>
              {refused ? uiText.worktrees.distrustedShort : worktree.dirty ? uiText.worktrees.dirty : uiText.worktrees.clean}
              {worktree.sourceDirtyAtCreation
                ? ` · ${uiText.worktrees.sourceWasDirty}`
                : ""}
              {sessions.filter(
                (session) => session.workspacePath === worktree.workspacePath,
              ).length
                ? ` · ${sessions
                    .filter(
                      (session) =>
                        session.workspacePath === worktree.workspacePath,
                    )
                    .map((session) => session.agent)
                    .join(", ")}`
                : ` · ${uiText.worktrees.noSessionHistory}`}
              {worktree.sessionIds.length
                ? ` · ${uiText.worktrees.liveCount(worktree.sessionIds.length)}`
                : ""}
              {worktree.setup && worktree.setup.status !== "passed" ? ` · ${uiText.worktreeNew.setupFailedShort}` : ""}
            </small>
          </button>
          {worktree.setup && worktree.setup.status !== "passed" && (
            <button disabled={loading || settingUp !== undefined} onClick={() => void runSetupAgain(worktree)} title={worktree.setup.command} type="button">
              {settingUp === worktree.id ? uiText.worktreeNew.settingUp : uiText.worktreeNew.retrySetup}
            </button>
          )}
          <button
            disabled={loading || Boolean(refused)}
            onClick={() => void reviewIntegration(worktree)}
            title={held}
            type="button"
          >
            {uiText.worktrees.reviewResult}
          </button>
          <button
            disabled={loading || worktree.sessionIds.length > 0 || Boolean(refused)}
            onClick={() => void reviewArchive(worktree)}
            title={held ?? (worktree.sessionIds.length ? uiText.worktrees.closeSessionsFirst : undefined)}
            type="button"
          >
            {relocation.archive}
          </button>
          <button
            disabled={loading || worktree.sessionIds.length > 0 || Boolean(refused)}
            onClick={() => setPending({ kind: "remove", worktree })}
            title={
              held ?? (worktree.sessionIds.length
                ? uiText.worktrees.closeSessionsFirst
                : uiText.worktrees.reviewRemoval)
            }
            type="button"
          >
            {uiText.worktrees.discardClean}
          </button>
          {refused && (
            <div className="git-distrust worktree-distrust" role="note">
              <p>{uiText.worktrees.distrusted}</p>
              <pre>{refused.message}</pre>
            </div>
          )}
          {worktree.cleanupError && (
            <span role="alert">
              {uiText.worktrees.cleanupIncomplete(worktree.cleanupError)}
            </span>
          )}
        </div>
        );
      })}
      {archived.length > 0 && <div className="worktree-archived">
        <small className="worktree-group-label">{relocation.archivedGroup(archived.length)}</small>
        {archived.map((worktree) => {
          const phase = worktree.archive?.phase;
          return <div className="worktree-row is-archived" key={worktree.id}>
            <button disabled title={worktree.workspacePath} type="button">
              <strong>{worktree.branch}</strong>
              <small>{phase === "saved" ? relocation.savedRow : phase === "restoring" ? relocation.restoringRow : relocation.archivedRow}</small>
            </button>
            {phase === "archived"
              ? <button disabled={loading} onClick={() => { setNotice(undefined); setPending({ kind: "restore", worktree }); }} type="button">{relocation.restore}</button>
              : <button disabled={loading} onClick={() => void resume(worktree)} type="button">{phase === "restoring" ? relocation.finishRestore : relocation.finishArchive}</button>}
          </div>;
        })}
      </div>}
      {state && state.worktrees.length === 0 && (
        <small>{uiText.worktrees.empty}</small>
      )}
      {notice && <span className="worktree-notice" role="status">{notice}</span>}
      {error && <span role="alert">{error}</span>}
      {pending && (
        <div
          className="worktree-review"
          role="alertdialog"
          aria-modal="true"
          ref={reviewRef}
          tabIndex={-1}
        >
          <strong>
            {pending.kind === "remove"
              ? uiText.worktrees.removeQuestion
              : pending.kind === "archive" ? relocation.archiveQuestion(pending.worktree.branch)
              : pending.kind === "restore" ? relocation.restoreQuestion(pending.worktree.branch)
              : uiText.worktrees.integrateQuestion}
          </strong>
          {pending.kind === "archive" ? (
            !pending.preview ? <p>{relocation.archiveReading}</p> : <>
              <p>{relocation.archiveReview(pending.preview.paths.length, pending.worktree.workspacePath, pending.worktree.branch)}</p>
              {(state?.worktreeincludePaths ?? []).length > 0 && <fieldset className="worktree-archive-ignored" disabled={loading}>
                <legend>{relocation.ignored}</legend>
                {state!.worktreeincludePaths.map((path) => <label key={path}><input checked={pending.include.includes(path)} onChange={(event) => void reviewArchive(pending.worktree, event.target.checked ? [...pending.include, path] : pending.include.filter((each) => each !== path), pending.discard)} type="checkbox" /><code>{path}</code></label>)}
              </fieldset>}
              {/* What the snapshot will not hold, each lost with the folder only when ticked. */}
              {pending.preview.ignoredPaths.length > 0 && <fieldset className="worktree-archive-ignored worktree-archive-discard" disabled={loading}>
                <legend>{relocation.ignoredHeading(pending.preview.ignoredPaths.length)}</legend>
                {pending.preview.ignoredPaths.map((path) => <label key={path}><input aria-label={`${relocation.discardLabel}: ${path}`} checked={pending.discard.includes(path)} onChange={(event) => void reviewArchive(pending.worktree, pending.include, event.target.checked ? [...pending.discard, path] : pending.discard.filter((each) => each !== path))} type="checkbox" /><code>{path}</code><small>{relocation.discardLabel}</small></label>)}
                <small>{pending.preview.ignoredPathsTruncated ? relocation.ignoredTruncated : relocation.ignoredDiscardNote}</small>
              </fieldset>}
              {pending.preview.blockedReasons.length > 0 && <ul className="blocked">{pending.preview.blockedReasons
                // The list above says what the ignored files need; its refusal would say it twice.
                .filter((reason) => pending.preview!.ignoredPaths.length === 0 || pending.preview!.ignoredPathsTruncated || !reason.startsWith("ignored files are not in the snapshot"))
                .map((reason) => <li key={reason}>{reasonText(reason)}</li>)}</ul>}
              <p>{relocation.archiveRestoreNote(shortCommit(pending.preview.head))}</p>
            </>
          ) : pending.kind === "restore" ? (
            <p>{relocation.restoreReview(pending.worktree.workspacePath, shortCommit(pending.worktree.head))}</p>
          ) : pending.kind === "remove" ? (
            <>
              <p>
                {uiText.worktrees.removeReview(pending.worktree.workspacePath)}
              </p>
              <label>
                <input
                  checked={deleteBranch}
                  onChange={(event) => setDeleteBranch(event.target.checked)}
                  type="checkbox"
                />{" "}
                {uiText.worktrees.deleteBranch}
              </label>
            </>
          ) : (
            <div className="worktree-integration-plan">
              <p>{uiText.worktrees.mergeDirection(pending.plan.sourceBranch, pending.plan.targetBranch)}</p>
              <small>{uiText.worktrees.changedPathCount(pending.plan.changedPaths.length)}</small>
              <ul>{pending.plan.changedPaths.map((path) => <li key={path}>{path}</li>)}</ul>
              {pending.plan.conflictPaths.length > 0 && <><strong>{uiText.worktrees.conflicts}</strong><ul className="conflicts">{pending.plan.conflictPaths.map((path) => <li key={path}>{path}</li>)}</ul>{pending.plan.conflictPreview && <div className="worktree-conflict-preview"><DiffContent patch={pending.plan.conflictPreview} /></div>}{pending.plan.conflictPreviewTruncated && <small>{uiText.worktrees.conflictPreviewTruncated}</small>}</>}
              {pending.plan.blockedReasons.length > 0 && <ul className="blocked">{pending.plan.blockedReasons.map((reason) => <li key={reason}>{reason}</li>)}</ul>}
            </div>
          )}
          <div>
            <button onClick={() => setPending(undefined)} type="button">
              {uiText.common.cancel}
            </button>
            {pending.kind === "integrate" ? <><button disabled={loading || !pending.plan.canMerge} onClick={() => void runPending(false)} type="button">{uiText.worktrees.mergeKeep}</button><button disabled={loading || !pending.plan.canMerge} onClick={() => void runPending(true)} type="button">{uiText.worktrees.mergeRemove}</button></>
              : pending.kind === "archive" ? <button className="primary" disabled={loading || !pending.preview || pending.preview.blockedReasons.length > 0} onClick={() => void runPending()} type="button">{relocation.archiveConfirm}</button>
              : pending.kind === "restore" ? <button className="primary" disabled={loading} onClick={() => void runPending()} type="button">{relocation.restoreConfirm}</button>
              : <button disabled={loading} onClick={() => void runPending()} type="button">{uiText.common.confirm}</button>}
          </div>
        </div>
      )}
    </section>
  );
}
