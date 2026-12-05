import { useCallback, useEffect, useState } from "react";

import type { CreateGitPullRequestParams } from "./generated/CreateGitPullRequestParams";
import type { CreateGitPullRequestResponse } from "./generated/CreateGitPullRequestResponse";
import type { GetGitRemoteStatusParams } from "./generated/GetGitRemoteStatusParams";
import type { GetGitRemoteStatusResponse } from "./generated/GetGitRemoteStatusResponse";
import type { PushGitParams } from "./generated/PushGitParams";
import type { PushGitResponse } from "./generated/PushGitResponse";
import type { SessionId } from "./generated/SessionId";
import { useUiText } from "./locale";
import { Icon } from "./Icon";
import { useModalBehavior } from "./modalBehavior";
import { usePullRequestText } from "./pullRequestText";
import { usePullRequestOfBranch } from "./PullRequests";
import { callAgentd } from "./rpc";

/**
 * Finishing Git work from the Changes panel: the remote and
 * upstream, the commits that would go, a push (setting the upstream when
 * there is none, or onto a new branch), and a pull request prepared from the
 * outgoing commits and created through a `gh` already signed in. Each is
 * reviewed first and tied to the state the panel shows; nothing signs in.
 */
export function GitRemoteSection({ branch, head, onChanged, onError, onOpenPullRequest, refreshKey, revision, sessionId }: {
  branch?: string;
  head?: string;
  onChanged: () => void;
  onError: (cause: unknown) => void;
  /** Where the branch's pull request opens; none, and the line is not asked for. */
  onOpenPullRequest?: (number: number) => void;
  refreshKey: number;
  /** The repository state the panel shows, which an action must still find. */
  revision: string;
  sessionId: SessionId;
}) {
  const uiText = useUiText();
  const text = uiText.git;
  const [remote, setRemote] = useState<GetGitRemoteStatusResponse>();
  const [pending, setPending] = useState<"push" | "pull_request">();
  const [working, setWorking] = useState(false);
  const [notice, setNotice] = useState<{ words: string; url?: string }>();
  const [newBranch, setNewBranch] = useState("");
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [draft, setDraft] = useState(false);
  const close = useCallback(() => { if (!working) setPending(undefined); }, [working]);
  const dialogRef = useModalBehavior(Boolean(pending), close, pending);

  // Read again when the branch or its head moved, or the panel was refreshed;
  // not for every edit in the working tree (it asks `gh` whether it is signed in).
  useEffect(() => {
    let disposed = false;
    const params: GetGitRemoteStatusParams = { sessionId };
    void (async () => {
      try {
        const next = await callAgentd<GetGitRemoteStatusResponse>("git.remoteStatus", params);
        if (!disposed) setRemote(next);
      } catch {
        // No remote reading leaves the panel as it was, without this part.
        if (!disposed) setRemote(undefined);
      }
    })();
    return () => { disposed = true; };
  }, [branch, head, refreshKey, sessionId]);

  // The branch's open pull request, asked of `gh` only once it is known to be signed in.
  const branchPullRequest = usePullRequestOfBranch(sessionId, branch, head, Boolean(onOpenPullRequest && remote?.pullRequest.ghAuthenticated && remote.remotes.length > 0));
  const prText = usePullRequestText();

  if (!remote?.repository) return null;
  const selected = remote.selectedRemote;
  if (remote.remotes.length === 0 || !selected) return <div className="git-remote"><small>{text.noRemote}</small></div>;
  const upstream = remote.upstream;
  const pr = remote.pullRequest;
  const canPush = !upstream || upstream.ahead > 0 || !remote.branch;
  const target = newBranch.trim() || remote.branch;

  async function push() {
    if (!selected || !target) return;
    setWorking(true);
    try {
      const params: PushGitParams = { sessionId, expectedRevision: revision, remote: selected, branch: newBranch.trim() || undefined };
      const response = await callAgentd<PushGitResponse>("git.push", params);
      setRemote(response.remoteStatus);
      setNotice({ words: text.pushed(response.branch, response.remote, response.setUpstream) });
      setPending(undefined);
      setNewBranch("");
      onChanged();
    } catch (cause) {
      onError(cause);
      onChanged();
    } finally { setWorking(false); }
  }

  async function createPullRequest() {
    if (!selected) return;
    setWorking(true);
    try {
      const params: CreateGitPullRequestParams = { sessionId, expectedRevision: revision, remote: selected, baseBranch: pr.baseBranch, headBranch: pr.headBranch, title: title.trim() || undefined, body, draft };
      const response = await callAgentd<CreateGitPullRequestResponse>("git.createPullRequest", params);
      setRemote(response.remoteStatus);
      // Only an https address opens, as a command's reported pull request does.
      setNotice({ words: text.pullRequestCreated(response.number), url: response.url && /^https:\/\//.test(response.url) ? response.url : undefined });
      setPending(undefined);
      onChanged();
    } catch (cause) {
      onError(cause);
      onChanged();
    } finally { setWorking(false); }
  }

  const commits = <ul>{remote.outgoingCommits.map((commit) => <li key={commit.id}><code>{commit.shortId}</code> {commit.subject}</li>)}</ul>;
  return <div className="git-remote">
    <div className="git-remote-line">
      <strong>{selected}</strong>
      <small>{upstream ? text.upstreamState(upstream.refName, upstream.ahead, upstream.behind) : text.noUpstream}</small>
    </div>
    <div className="git-review-actions">
      <span>{text.outgoing(remote.outgoingCommits.length)}</span>
      <button disabled={!canPush || working} onClick={() => { setNotice(undefined); setPending("push"); }} type="button">{text.push}</button>
      <button disabled={!pr.available || working} onClick={() => { setNotice(undefined); setTitle(pr.title); setBody(pr.body); setDraft(false); setPending("pull_request"); }} type="button">{text.createPullRequest}</button>
    </div>
    {!pr.available && pr.unavailableReason && !branchPullRequest && <small className="git-remote-note">{text.pullRequestUnavailable(pr.unavailableReason, pr.baseBranch, pr.unavailableDetail)}</small>}
    {branchPullRequest && onOpenPullRequest && <div className="git-remote-pr">
      <span><Icon name="pullRequest" size={13} /><span>{prText.entry(branchPullRequest.number)}{prText.decision(branchPullRequest.reviewDecision) && <small> · {prText.decision(branchPullRequest.reviewDecision)}</small>}</span></span>
      <button className="text-button" onClick={() => onOpenPullRequest(branchPullRequest.number)} type="button">{prText.open}</button>
    </div>}
    {notice && <div className="git-notice" role="status">{notice.words}{notice.url && <> <a href={notice.url} rel="noreferrer" target="_blank">{notice.url}</a></>}</div>}
    {pending === "push" && <div aria-label={text.reviewPush(target ?? "", selected)} aria-modal="true" className="git-confirm" ref={dialogRef} role="dialog" tabIndex={-1}><div>
      <strong>{text.reviewPush(target ?? "", selected)}</strong>
      <p>{text.revalidate(revision)}</p>
      {remote.outgoingCommits.length > 0 ? <>{<small>{text.outgoing(remote.outgoingCommits.length)}</small>}{commits}</> : <p>{text.nothingOutgoing}</p>}
      {(!upstream || newBranch.trim()) && target && <p>{text.setsUpstream(`${selected}/${target}`)}</p>}
      <label className="git-field"><span>{remote.branch ? text.newBranch : text.newBranchRequired}</span>
        <input onChange={(event) => setNewBranch(event.target.value)} spellCheck={false} type="text" value={newBranch} />
      </label>
      <div>
        <button disabled={working} onClick={close} type="button">{uiText.common.cancel}</button>
        <button className="primary" disabled={working || !target} onClick={() => void push()} type="button">{working ? text.pushing : text.push}</button>
      </div>
    </div></div>}
    {pending === "pull_request" && <div aria-label={text.reviewPullRequest(pr.headBranch ?? "", pr.baseBranch ?? "")} aria-modal="true" className="git-confirm" ref={dialogRef} role="dialog" tabIndex={-1}><div>
      <strong>{text.reviewPullRequest(pr.headBranch ?? "", pr.baseBranch ?? "")}</strong>
      <p>{text.revalidate(revision)}</p>
      {pr.needsPush && <p>{text.pushesFirst(selected)}</p>}
      <label className="git-field"><span>{text.prTitle}</span>
        <input onChange={(event) => setTitle(event.target.value)} type="text" value={title} />
      </label>
      <label className="git-field"><span>{text.prBody}</span>
        <textarea onChange={(event) => setBody(event.target.value)} rows={5} value={body} />
      </label>
      <label className="git-check"><input checked={draft} onChange={(event) => setDraft(event.target.checked)} type="checkbox" />{text.prDraft}</label>
      <small>{text.outgoing(pr.commits.length)}</small>
      <ul>{pr.commits.map((commit) => <li key={commit.id}><code>{commit.shortId}</code> {commit.subject}</li>)}</ul>
      <div>
        <button disabled={working} onClick={close} type="button">{uiText.common.cancel}</button>
        <button className="primary" disabled={working || !title.trim()} onClick={() => void createPullRequest()} type="button">{working ? text.creatingPullRequest : text.createPullRequest}</button>
      </div>
    </div></div>}
  </div>;
}
