import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { GetGitHistoryParams } from "./generated/GetGitHistoryParams";
import type { GetGitHistoryResponse } from "./generated/GetGitHistoryResponse";
import type { GetGitStatusParams } from "./generated/GetGitStatusParams";
import type { GetGitStatusResponse } from "./generated/GetGitStatusResponse";
import type { GetTurnFileAttributionParams } from "./generated/GetTurnFileAttributionParams";
import type { GetTurnFileAttributionResponse } from "./generated/GetTurnFileAttributionResponse";
import type { GitFileChange } from "./generated/GitFileChange";
import type { GitMutationKind } from "./generated/GitMutationKind";
import type { MutateGitParams } from "./generated/MutateGitParams";
import type { MutateGitResponse } from "./generated/MutateGitResponse";
import type { RelPath } from "./generated/RelPath";
import type { SessionId } from "./generated/SessionId";
import { callAgentd } from "./rpc";
import { GitRemoteSection } from "./GitRemoteSection";
import { gitDistrust } from "./gitRefusal";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";

interface GitPanelProps {
  latestCompletedTurnId?: string;
  onError: (error: unknown) => void;
  /** `repository` names the change's repository in a project of several. */
  onOpenDiff: (change: GitFileChange, repository?: string) => void;
  /** Each status read, so the Changes tab's count follows this view's. */
  onStatus?: (sessionId: SessionId, status: GetGitStatusResponse) => void;
  /** The branch's GitHub pull request, opened where pull requests are read. */
  onOpenPullRequest?: (number: number) => void;
  refreshKey: number;
  selectedPath?: RelPath;
  /** The repository of the diff open beside, when a project has several. */
  selectedRepository?: string;
  sessionId: SessionId;
}
const kindLabel: Record<GitFileChange["kind"], string> = {
  added: "A",
  modified: "M",
  deleted: "D",
  renamed: "R",
  copied: "C",
  untracked: "U",
  conflicted: "!",
  other: "·",
};
function displayName(path: RelPath) {
  return path.split("/").at(-1) ?? path;
}

export function GitPanel({
  latestCompletedTurnId,
  onError,
  onOpenDiff,
  onOpenPullRequest,
  onStatus,
  refreshKey,
  selectedPath,
  selectedRepository,
  sessionId,
}: GitPanelProps) {
  const uiText = useUiText();
  const onStatusRef = useRef(onStatus);
  onStatusRef.current = onStatus;
  const statusPollInFlight = useRef(new Set<string>());
  const sessionIdRef = useRef(sessionId);
  sessionIdRef.current = sessionId;
  const refreshRequestRef = useRef(0);
  const [status, setStatus] = useState<GetGitStatusResponse>();
  const [history, setHistory] = useState<GetGitHistoryResponse>();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState(false);
  // Git's words when it does not trust the folder's owner: said in the panel, not as a failure toast.
  const [distrust, setDistrust] = useState<string>();
  const [selected, setSelected] = useState<Set<RelPath>>(() => new Set());
  const [pending, setPending] = useState<GitMutationKind>();
  const [pendingBranch, setPendingBranch] = useState<string>();
  const [commitMessage, setCommitMessage] = useState("");
  const [mutating, setMutating] = useState(false);
  const [notice, setNotice] = useState<string>();
  const [undoAvailable, setUndoAvailable] = useState(false);
  const [attribution, setAttribution] = useState<GetTurnFileAttributionResponse>();
  // The repository looked at in a project of several; none named is the
  // primary one, as the service reads a request that names none.
  const [repository, setRepository] = useState<string>();
  const repositoryRef = useRef(repository);
  repositoryRef.current = repository;
  const inRepository = repository ? { repository } : {};
  const closeReview = useCallback(() => {
    if (!mutating) {
      setPending(undefined);
      setPendingBranch(undefined);
    }
  }, [mutating]);
  const reviewRef = useModalBehavior(Boolean(pending), closeReview);

  const refresh = useCallback(async () => {
    const requestId = ++refreshRequestRef.current;
    setLoading(true);
    setError(false);
    setDistrust(undefined);
    try {
      const statusParams: GetGitStatusParams = { sessionId, ...inRepository };
      const nextStatus = await callAgentd<GetGitStatusResponse>(
        "git.status",
        statusParams,
      );
      if (refreshRequestRef.current !== requestId || sessionIdRef.current !== sessionId || repositoryRef.current !== repository) return;
      setStatus(nextStatus);
      onStatusRef.current?.(sessionId, nextStatus);
      setSelected(
        (current) =>
          new Set(
            [...current].filter((path) =>
              nextStatus.changes.some((change) => change.path === path),
            ),
          ),
      );
      if (nextStatus.repository) {
        const historyParams: GetGitHistoryParams = { sessionId, ...inRepository };
        const nextHistory = await callAgentd<GetGitHistoryResponse>("git.history", historyParams);
        if (refreshRequestRef.current !== requestId || sessionIdRef.current !== sessionId) return;
        setHistory(nextHistory);
      } else setHistory(undefined);
    } catch (cause) {
      if (refreshRequestRef.current !== requestId || sessionIdRef.current !== sessionId) return;
      const refused = gitDistrust(cause);
      if (refused) { setDistrust(refused); return; }
      setError(true);
      onError(cause);
    } finally {
      if (refreshRequestRef.current === requestId && sessionIdRef.current === sessionId) setLoading(false);
    }
  }, [onError, sessionId, repository]);
  useEffect(() => {
    void refresh();
  }, [refresh, refreshKey]);
  useEffect(() => {
    if (!status?.repository || mutating) return;
    let disposed = false;
    const interval = globalThis.setInterval(() => {
      if (statusPollInFlight.current.has(sessionId)) return;
      statusPollInFlight.current.add(sessionId);
      void (async () => {
        try {
          const statusParams: GetGitStatusParams = { sessionId, ...(repository ? { repository } : {}) };
          const nextStatus = await callAgentd<GetGitStatusResponse>("git.status", statusParams);
          if (disposed || sessionIdRef.current !== sessionId || repositoryRef.current !== repository) return;
          onStatusRef.current?.(sessionId, nextStatus);
          setStatus((current) => {
            if (!current || current.revision === nextStatus.revision) return current;
            setSelected((selectedPaths) => new Set([...selectedPaths].filter((path) =>
              nextStatus.changes.some((change) => change.path === path),
            )));
            return nextStatus;
          });
        } catch {
          // A failed poll does not blank the reviewed Git state.
        } finally {
          statusPollInFlight.current.delete(sessionId);
        }
      })();
    }, 2_500);
    return () => {
      disposed = true;
      globalThis.clearInterval(interval);
    };
  }, [mutating, sessionId, status?.repository, status?.revision, repository]);
  useEffect(() => {
    if (!latestCompletedTurnId) {
      setAttribution(undefined);
      return;
    }
    let disposed = false;
    const load = async () => {
      for (let attempt = 0; attempt < 8 && !disposed; attempt += 1) {
        try {
          const params: GetTurnFileAttributionParams = { sessionId, turnId: latestCompletedTurnId };
          const response = await callAgentd<GetTurnFileAttributionResponse>("git.turnChanges", params);
          if (response.available) {
            if (!disposed) setAttribution(response);
            return;
          }
        } catch (cause) {
          if (!disposed) onError(cause);
          return;
        }
        await new Promise((resolve) => globalThis.setTimeout(resolve, 150));
      }
    };
    void load();
    return () => { disposed = true; };
  }, [latestCompletedTurnId, onError, sessionId]);

  const repositories = status?.repositories ?? [];
  const primaryRepository = repositories.find((each) => each.primary)?.repository;
  const shownRepository = status?.targetRepository ?? primaryRepository;
  const onPrimary = repositories.length <= 1 || shownRepository === primaryRepository;
  function choose(next: string | undefined) {
    if (next === repository) return;
    setRepository(next);
    setSelected(new Set());
    setNotice(undefined);
    setUndoAvailable(false);
    setPending(undefined);
  }

  const selectedChanges = useMemo(
    () => status?.changes.filter((change) => selected.has(change.path)) ?? [],
    [selected, status],
  );
  const canStage = selectedChanges.some((change) => change.unstaged);
  const canUnstage = selectedChanges.some((change) => change.staged);
  const canRestore = selectedChanges.length > 0
    && selectedChanges.every((change) => change.unstaged && change.kind !== "untracked" && change.kind !== "conflicted");
  const isUntrackedDirectory = (change: GitFileChange) =>
    change.kind === "untracked"
    && (status?.changes.some((other) => other.path.startsWith(`${change.path}/`)) ?? false);
  const canRemoveUntracked = selectedChanges.length > 0
    && selectedChanges.every((change) => change.kind === "untracked" && !isUntrackedDirectory(change));
  const canRemoveUntrackedDir = selectedChanges.length > 0
    && selectedChanges.every((change) => isUntrackedDirectory(change));
  const canHardReset = (status?.changes.some((change) => change.kind !== "untracked" && (change.staged || change.unstaged)) ?? false);
  const canForceSwitch = (status?.changes.some((change) => change.kind !== "untracked" && (change.staged || change.unstaged)) ?? false);
  const stagedCount =
    status?.changes.filter((change) => change.staged).length ?? 0;

  async function confirmMutation() {
    if (!pending || !status) return;
    setMutating(true);
    try {
      const params: MutateGitParams = {
        sessionId,
        ...inRepository,
        expectedRevision: status.revision,
        kind: pending,
        paths:
          pending === "commit" || pending === "switch_branch" || pending === "hard_reset" || pending === "force_checkout" || pending === "undo_destructive"
            ? []
            : selectedChanges.map((change) => change.path),
        message: pending === "commit" ? commitMessage : undefined,
        branch: pending === "switch_branch" || pending === "force_checkout" ? pendingBranch : undefined,
      };
      const response = await callAgentd<MutateGitResponse>(
        "git.mutate",
        params,
      );
      setStatus(response.status);
      setSelected(new Set());
      setUndoAvailable(response.undoAvailable);
      setNotice(response.summary);
      setCommitMessage("");
      setPending(undefined);
      setPendingBranch(undefined);
      const historyParams: GetGitHistoryParams = { sessionId, ...inRepository };
      setHistory(
        await callAgentd<GetGitHistoryResponse>("git.history", historyParams),
      );
    } catch (cause) {
      onError(cause);
      await refresh();
    } finally {
      setMutating(false);
    }
  }

  return (
    <section className="inspector-section git-section">
      <div className="section-heading">
        <span className="section-label">{uiText.git.review}</span>
        <button
          aria-label={uiText.git.refreshStatus}
          className="mini-action"
          disabled={loading || mutating}
          onClick={() => void refresh()}
          title={uiText.git.refreshStatus}
          type="button"
        >
          ↻
        </button>
      </div>
      {loading && !status ? (
        <div className="inspector-empty">{uiText.git.reading}</div>
      ) : distrust ? (
        <div className="inspector-empty git-distrust" role="note"><p>{uiText.git.distrusted}</p><pre>{distrust}</pre></div>
      ) : error ? (
        <div className="inspector-empty error">{uiText.git.unavailable}</div>
      ) : status && !status.repository ? (
        <div className="inspector-empty">{uiText.git.notRepository}</div>
      ) : status ? (
        <>
          {repositories.length > 1 && <div aria-label={uiText.git.repositories} className="git-repositories" role="radiogroup">
            {repositories.map((each) => <button aria-checked={each.repository === shownRepository} className="git-repository" key={each.repository}
              onClick={() => choose(each.primary ? undefined : each.repository)} role="radio" title={each.repository} type="button">
              <span className="git-repository-name">{each.name}{each.primary && <em>{uiText.git.primaryRepository}</em>}</span>
              <small>{each.isRepository ? each.branch ?? uiText.git.detachedHead : uiText.git.notRepository}</small>
              <span className="count-badge">{each.changes.length}</span>
            </button>)}
          </div>}
          <div className="git-summary">
            <span className="git-branch-mark" />
            <span>
              <strong>{status.branch ?? uiText.git.detachedHead}</strong>
              <small>{status.head ?? uiText.git.noCommits}</small>
            </span>
            <span className="count-badge">{status.changes.length}</span>
          </div>
          {onPrimary && <GitRemoteSection branch={status.branch} head={status.head} onChanged={() => void refresh()} onError={onError} onOpenPullRequest={onOpenPullRequest} refreshKey={refreshKey} revision={status.revision} sessionId={sessionId} />}
          {(canHardReset || undoAvailable) && (
            <div className="git-review-actions">
              <button
                disabled={!canHardReset || mutating}
                onClick={() => setPending("hard_reset")}
                type="button"
              >
                {uiText.git.hardReset}
              </button>
              <button
                disabled={!undoAvailable || mutating}
                onClick={() => setPending("undo_destructive")}
                type="button"
              >
                {uiText.git.undoDestructive}
              </button>
            </div>
          )}
          {attribution && onPrimary && (
            <div className="turn-file-attribution">
              <strong>{uiText.git.turnChanges}</strong>
              <small>
                {attribution.scope === "managed_worktree_window"
                  ? uiText.git.managedWindow
                  : uiText.git.workspaceWindow}
              </small>
              {attribution.changes.length === 0 ? (
                <span>{uiText.git.noTurnChanges}</span>
              ) : (
                <ul>
                  {attribution.changes.map((change) => (
                    <li key={change.path}>
                      <code>{change.path}</code>
                      <span>{change.beforeStatus ?? "clean"} → {change.afterStatus ?? "clean"}</span>
                    </li>
                  ))}
                </ul>
              )}
              {attribution.truncated && <small>{uiText.git.attributionTruncated}</small>}
            </div>
          )}
          {notice && (
            <div className="git-notice" role="status">
              {notice}
            </div>
          )}
          {status.changes.length > 0 ? (
            <>
              <div className="git-review-actions">
                <span>
                  {selected.size > 0
                    ? uiText.git.selected(selected.size)
                    : uiText.git.selectFiles}
                </span>
                <button
                  disabled={!canStage || mutating}
                  onClick={() => setPending("stage")}
                  type="button"
                >
                  {uiText.git.stage}
                </button>
                <button
                  disabled={!canUnstage || mutating}
                  onClick={() => setPending("unstage")}
                  type="button"
                >
                  {uiText.git.unstage}
                </button>
                <button
                  disabled={!canRestore || mutating}
                  onClick={() => setPending("restore_worktree")}
                  type="button"
                >
                  {uiText.git.discard}
                </button>
                <button
                  disabled={!canRemoveUntracked || mutating}
                  onClick={() => setPending("remove_untracked")}
                  type="button"
                >
                  {uiText.git.deleteUntracked}
                </button>
                <button
                  disabled={!canRemoveUntrackedDir || mutating}
                  onClick={() => setPending("remove_untracked_dir")}
                  type="button"
                >
                  {uiText.git.deleteUntrackedDir}
                </button>
              </div>
              <div className="git-change-list">
                {status.changes.map((change) => (
                  <div
                    className={`git-change-row ${selectedPath === change.path && (selectedRepository ?? primaryRepository) === shownRepository ? "selected" : ""}`}
                    key={`${change.status}:${change.path}`}
                  >
                    <label>
                      <input
                        aria-label={uiText.git.selectPath(change.path)}
                        checked={selected.has(change.path)}
                        onChange={(event) =>
                          setSelected((current) => {
                            const next = new Set(current);
                            if (event.target.checked) next.add(change.path);
                            else next.delete(change.path);
                            return next;
                          })
                        }
                        type="checkbox"
                      />
                    </label>
                    <button
                      className="git-change"
                      onClick={() => onOpenDiff(change, onPrimary ? undefined : shownRepository)}
                      title={`${change.path} · ${[change.staged && uiText.git.stagedState, change.unstaged && uiText.git.unstagedState].filter(Boolean).join(" + ")}`}
                      type="button"
                    >
                      <span className={`git-kind ${change.kind}`}>
                        {kindLabel[change.kind]}
                      </span>
                      <span>
                        <strong>{displayName(change.path)}</strong>
                        <small>{change.path}</small>
                      </span>
                      <span className="git-layers">
                        {change.staged ? "S" : ""}
                        {change.unstaged ? "W" : ""}
                      </span>
                    </button>
                  </div>
                ))}
              </div>
            </>
          ) : (
            <div className="inspector-empty clean">{uiText.git.clean}</div>
          )}
          <div className="git-commit-form">
            <label>
              <span>{uiText.git.commitReviewed}</span>
              <textarea
                maxLength={4096}
                onChange={(event) => setCommitMessage(event.target.value)}
                placeholder={uiText.git.commitMessage}
                rows={2}
                value={commitMessage}
              />
            </label>
            <button
              disabled={stagedCount === 0 || !commitMessage.trim() || mutating}
              onClick={() => setPending("commit")}
              type="button"
            >
              {uiText.git.reviewCommit(stagedCount)}
            </button>
          </div>
          <details className="git-history">
            <summary>{uiText.git.history}</summary>
            <div className="git-branch-list">
              {history?.branches.map((branch) => (
                <span
                  className={branch.current ? "current" : ""}
                  key={branch.name}
                >
                  <strong>{branch.name}</strong>
                  <small>{branch.head}</small>
                  {branch.current ? (
                    <em>{uiText.git.alreadyOnBranch}</em>
                  ) : (
                    <>
                      <button
                        disabled={mutating}
                        onClick={() => {
                          setPendingBranch(branch.name);
                          setPending("switch_branch");
                        }}
                        type="button"
                      >
                        {uiText.git.switchTo(branch.name)}
                      </button>
                      {canForceSwitch && (
                        <button
                          disabled={mutating}
                          onClick={() => {
                            setPendingBranch(branch.name);
                            setPending("force_checkout");
                          }}
                          type="button"
                        >
                          {uiText.git.forceSwitch(branch.name)}
                        </button>
                      )}
                    </>
                  )}
                </span>
              ))}
            </div>
            <div className="git-commit-list">
              {history?.commits.map((commit) => (
                <span key={commit.id}>
                  <code>{commit.shortId}</code>
                  <strong>{commit.subject}</strong>
                  <small>
                    {commit.author} · {commit.authoredAt}
                  </small>
                </span>
              ))}
            </div>
          </details>
        </>
      ) : null}
      {pending && status && (
        <div
          className="git-confirm"
          role="dialog"
          aria-modal="true"
          aria-label={uiText.git.confirmOperation(uiText.git.mutationLabel(pending))}
          ref={reviewRef}
          tabIndex={-1}
        >
          <div>
            <strong>{uiText.git.reviewOperation(uiText.git.mutationLabel(pending))}</strong>
            <p>{uiText.git.revalidate(status.revision)}</p>
            {pending === "restore_worktree" && <p>{uiText.git.restoreReview}</p>}
            {pending === "remove_untracked" && <p>{uiText.git.removeUntrackedReview}</p>}
            {pending === "remove_untracked_dir" && <p>{uiText.git.removeUntrackedDirReview}</p>}
            {pending === "hard_reset" && <p>{uiText.git.hardResetReview}</p>}
            {pending === "force_checkout" && pendingBranch && <p>{uiText.git.forceCheckoutReview(pendingBranch)}</p>}
            {pending === "undo_destructive" && <p>{uiText.git.undoReview}</p>}
            {pending === "switch_branch" && pendingBranch && <p>{uiText.git.switchReview(pendingBranch)}</p>}
            {pending === "commit" ? (
              <>
                <small>{uiText.git.stagedPaths(stagedCount)}</small>
                <ul>
                  {status.changes
                    .filter((change) => change.staged)
                    .map((change) => (
                      <li key={change.path}>{change.path}</li>
                    ))}
                </ul>
                <pre>{commitMessage}</pre>
              </>
            ) : pending === "switch_branch" || pending === "force_checkout" || pending === "hard_reset" || pending === "undo_destructive" ? (
              <code>{pendingBranch ?? status.head ?? status.revision}</code>
            ) : (
              <ul>
                {selectedChanges.map((change) => (
                  <li key={change.path}>{change.path}</li>
                ))}
              </ul>
            )}
            <div>
              <button
                disabled={mutating}
                onClick={() => {
                  setPending(undefined);
                  setPendingBranch(undefined);
                }}
                type="button"
              >
                {uiText.common.cancel}
              </button>
              <button
                className="primary"
                disabled={mutating}
                onClick={() => void confirmMutation()}
                type="button"
              >
                {mutating
                  ? uiText.git.applying
                  : uiText.git.confirmOperation(uiText.git.mutationLabel(pending))}
              </button>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
