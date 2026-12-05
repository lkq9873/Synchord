import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { DiffContent } from "./DiffContent";
import type { CommentPullRequestResponse } from "./generated/CommentPullRequestResponse";
import type { GetPullRequestResponse } from "./generated/GetPullRequestResponse";
import type { ListPullRequestsResponse } from "./generated/ListPullRequestsResponse";
import type { MergePullRequestResponse } from "./generated/MergePullRequestResponse";
import type { PreviewPullRequestFixResponse } from "./generated/PreviewPullRequestFixResponse";
import type { PullRequestCheck } from "./generated/PullRequestCheck";
import type { PullRequestDetail } from "./generated/PullRequestDetail";
import type { PullRequestMergeMethod } from "./generated/PullRequestMergeMethod";
import type { PullRequestReviewEvent } from "./generated/PullRequestReviewEvent";
import type { PullRequestReviewThread } from "./generated/PullRequestReviewThread";
import type { PullRequestSummary } from "./generated/PullRequestSummary";
import type { ReadPullRequestCheckLogResponse } from "./generated/ReadPullRequestCheckLogResponse";
import type { ReadPullRequestDiffResponse } from "./generated/ReadPullRequestDiffResponse";
import type { ReviewPullRequestResponse } from "./generated/ReviewPullRequestResponse";
import type { SendPullRequestFixParams } from "./generated/SendPullRequestFixParams";
import type { SendPullRequestFixResponse } from "./generated/SendPullRequestFixResponse";
import { Icon } from "./Icon";
import { useLocale } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { usePullRequestText, type PullRequestText } from "./pullRequestText";
import { callAgentd } from "./rpc";
import { serviceMessage } from "./serviceText";

/**
 * GitHub pull requests of the conversation's repository, read and
 * written through the `gh` already signed in on this computer: the open
 * ones, one with its summary, changes and checks, the feedback and failed
 * checks given to a conversation to fix, and GitHub's own decisions -- a
 * comment, a review, a merge -- each confirmed against the head it was shown.
 * The service never signs in; a missing or signed-out `gh` is said as such.
 */

const short = (oid: string | undefined) => (oid ?? "").slice(0, 7);
const words = (cause: unknown) => cause instanceof Error ? cause.message : String(cause);
const failed = (check: PullRequestCheck) => ["failed", "timed_out", "cancelled", "action_required"].includes(check.status);

function useServiceWords() {
  const locale = useLocale();
  return useCallback((cause: unknown) => serviceMessage(locale, words(cause)), [locale]);
}

/** The feedback and failed checks chosen to be given to a conversation. */
export interface FixSelection { threadIds: string[]; reviewIds: string[]; commentIds: string[]; failedCheckIds: string[] }
const NONE: FixSelection = { threadIds: [], reviewIds: [], commentIds: [], failedCheckIds: [] };
const count = (selection: FixSelection) => selection.threadIds.length + selection.reviewIds.length + selection.commentIds.length + selection.failedCheckIds.length;

function groups(listing: ListPullRequestsResponse, text: PullRequestText): { label: string; rows: PullRequestSummary[] }[] {
  const taken = new Set<number>();
  const take = (rows: PullRequestSummary[]) => rows.filter((row) => !taken.has(row.number) && (taken.add(row.number), true));
  return [
    { label: text.currentBranch, rows: take(listing.pullRequests.filter((row) => row.matchesCurrentBranch)) },
    { label: text.requested, rows: take(listing.pullRequests.filter((row) => row.reviewRequestedFromMe)) },
    { label: text.mine, rows: take(listing.pullRequests.filter((row) => row.isMine)) },
    { label: text.others, rows: take(listing.pullRequests) },
  ].filter((group) => group.rows.length > 0);
}

/** Why pull requests cannot be read here, in the reader's language. */
function unavailableWords(listing: ListPullRequestsResponse, text: PullRequestText): string | undefined {
  // The service says why first: a folder that is no repository, or one with
  // no remote, is answered before gh is asked at all.
  if (listing.available) return undefined;
  if (listing.unavailableReason) return text.unavailable(listing.unavailableReason, listing.unavailableDetail);
  if (!listing.ghAvailable) return text.noGh;
  if (!listing.ghAuthenticated) return text.ghSignedOut;
  return text.unavailable(undefined, listing.unavailableDetail);
}

/** The open pull requests: this branch's, those asking for the person's review, theirs, others. */
export function PullRequestList({ onOpen, onRead, sessionId }: { onOpen: (number: number) => void; onRead?: (listing: ListPullRequestsResponse) => void; sessionId: string }) {
  const text = usePullRequestText();
  const said = useServiceWords();
  const [listing, setListing] = useState<ListPullRequestsResponse>();
  const [failure, setFailure] = useState<string>();
  const [reading, setReading] = useState(false);
  // Told of each reading, without the reading depending on who is told.
  const onReadRef = useRef(onRead);
  onReadRef.current = onRead;
  const read = useCallback(async () => {
    setReading(true); setFailure(undefined);
    try {
      const next = await callAgentd<ListPullRequestsResponse>("git.pr.list", { sessionId });
      setListing(next);
      onReadRef.current?.(next);
    } catch (cause) { setFailure(said(cause)); }
    finally { setReading(false); }
  }, [said, sessionId]);
  useEffect(() => { setListing(undefined); void read(); }, [read]);

  const unavailable = listing && unavailableWords(listing, text);
  return <section aria-label={text.title} className="pr-view">
    <div className="pr-heading">
      <strong>{listing?.repoSlug ?? text.title}</strong>
      <small>{listing && !unavailable ? [text.openCount(listing.pullRequests.length), listing.viewerLogin ? text.signedInAs(listing.viewerLogin) : ""].filter(Boolean).join(" · ") : ""}</small>
      <button aria-label={text.refresh} className="mini-action" disabled={reading} onClick={() => void read()} title={text.refresh} type="button">↻</button>
    </div>
    {!listing && !failure && <p className="pr-note">{text.reading}</p>}
    {failure && <p className="pr-failure" role="alert">{failure}</p>}
    {unavailable && <p className="pr-note" role="status">{unavailable}</p>}
    {listing && !unavailable && listing.pullRequests.length === 0 && <p className="pr-note">{text.none}</p>}
    {listing && !unavailable && groups(listing, text).map((group) => <div className="pr-group" key={group.label}>
      <h4>{group.label}</h4>
      {group.rows.map((row) => <button className={`pr-row${row.matchesCurrentBranch ? " is-current" : ""}${row.isDraft ? " is-draft" : ""}`} key={row.number} onClick={() => onOpen(row.number)} type="button">
        <Icon name="pullRequest" size={14} />
        <span>
          <strong>{row.title}</strong>
          <small>{text.line(row.number, row.headRefName, row.baseRefName, row.changedFiles, row.additions, row.deletions)}</small>
          <span className="pr-tags">
            {row.isDraft && <span className="pr-tag">{text.draft}</span>}
            {text.decision(row.reviewDecision) && <span className={`pr-tag${row.reviewDecision === "approved" ? " good" : row.reviewDecision === "changes_requested" ? " bad" : ""}`}>{text.decision(row.reviewDecision)}</span>}
            {row.reviewRequestedFromMe && <span className="pr-tag wait">{text.askedOfYou}</span>}
          </span>
        </span>
      </button>)}
    </div>)}
    {listing && !unavailable && listing.pullRequests.length > 0 && <p className="pr-note">{listing.truncated ? `${text.truncated(listing.pullRequests.length)} ` : ""}{text.onlyOpen}</p>}
  </section>;
}

type Tab = "summary" | "changes" | "checks";

/**
 * One pull request: its summary (description, failed checks, review threads,
 * reviews and comments, each of which can be given to an Agent), its changes
 * file by file, and its checks with their logs; then what can be done with it.
 */
export function PullRequestDetailView({ agentName, backLabel, conversationTitle, number, onBack, onSent, renderMarkdown, sessionId, viewerLogin }: {
  agentName: string;
  backLabel: string;
  conversationTitle: string;
  number: number;
  onBack: () => void;
  /** A fix was sent to this conversation: the caller shows it. */
  onSent: (response: SendPullRequestFixResponse) => void;
  renderMarkdown: (text: string) => ReactNode;
  sessionId: string;
  viewerLogin?: string;
}) {
  const text = usePullRequestText();
  const said = useServiceWords();
  const [detail, setDetail] = useState<PullRequestDetail>();
  const [failure, setFailure] = useState<string>();
  const [tab, setTab] = useState<Tab>("summary");
  const [selection, setSelection] = useState<FixSelection>(NONE);
  const [dialog, setDialog] = useState<"fix" | "comment" | "review" | "merge">();
  const [notice, setNotice] = useState<string>();
  const read = useCallback(async () => {
    setFailure(undefined);
    try {
      const response = await callAgentd<GetPullRequestResponse>("git.pr.get", { sessionId, number });
      setDetail(response.pullRequest);
      // What was chosen of an older head may be gone; keep only what is still there.
      setSelection((current) => ({
        threadIds: current.threadIds.filter((id) => response.pullRequest.reviewThreads.some((thread) => thread.id === id)),
        reviewIds: current.reviewIds.filter((id) => response.pullRequest.reviews.some((review) => review.id === id)),
        commentIds: current.commentIds.filter((id) => response.pullRequest.comments.some((comment) => comment.id === id)),
        failedCheckIds: current.failedCheckIds.filter((id) => response.pullRequest.checks.some((check) => check.id === id)),
      }));
    } catch (cause) { setFailure(said(cause)); }
  }, [number, said, sessionId]);
  useEffect(() => { setDetail(undefined); setSelection(NONE); setTab("summary"); void read(); }, [read]);

  const pick = (kind: keyof FixSelection, id: string, on: boolean) => setSelection((current) => ({ ...current, [kind]: on ? [...current[kind], id] : current[kind].filter((each) => each !== id) }));
  const freshness = detail?.freshness;
  const failedChecks = detail?.checks.filter(failed) ?? [];

  return <section aria-label={detail ? `#${number} ${detail.title}` : `#${number}`} className="pr-detail">
    <div className="pr-detail-head">
      <button className="pr-back" onClick={onBack} type="button">‹ {backLabel}</button>
      <h3>#{number} {detail?.title ?? ""}</h3>
      {detail && <small>{[`${detail.identity.headRefName} → ${detail.identity.baseRefName}`, text.by(detail.authorLogin), text.state(detail.state, detail.isDraft), text.stats(detail.changedFiles, detail.additions, detail.deletions)].join(" · ")}</small>}
      {freshness && <small className="pr-fresh">{freshness.headMatchesLocal ? text.fresh(short(freshness.headRefOid))
        : freshness.localBranch === freshness.headRefName && freshness.localHeadOid ? text.behind(short(freshness.localHeadOid), short(freshness.headRefOid)) : text.notLocal(short(freshness.headRefOid))}</small>}
    </div>
    {failure && <p className="pr-failure" role="alert">{failure} <button className="text-button" onClick={() => void read()} type="button">{text.refresh}</button></p>}
    {!detail && !failure && <p className="pr-note">{text.reading}</p>}
    {detail && <>
      <div className="pr-subtabs" role="tablist">
        {(["summary", "changes", "checks"] as const).map((each) => <button aria-selected={tab === each} key={each} onClick={() => setTab(each)} role="tab" type="button">
          {each === "summary" ? text.summary : each === "changes" ? text.changes(detail.changedFiles) : text.checks(detail.checksSummary.total)}
        </button>)}
      </div>
      <div className="pr-body">
        {tab === "summary" && <Summary detail={detail} failedChecks={failedChecks} pick={pick} renderMarkdown={renderMarkdown} selection={selection} sessionId={sessionId} />}
        {tab === "changes" && <Changes detail={detail} pick={pick} selection={selection} sessionId={sessionId} />}
        {tab === "checks" && <Checks detail={detail} pick={pick} selection={selection} sessionId={sessionId} />}
        {notice && <p className="pr-notice" role="status">{notice}</p>}
      </div>
      <div className="pr-actions">
        <button className="button primary" disabled={count(selection) === 0} onClick={() => setDialog("fix")} type="button">{text.fix(count(selection))}</button>
        <span className="spacer" />
        <button disabled={detail.state !== "open"} onClick={() => setDialog("comment")} type="button">{text.comment}</button>
        <button disabled={detail.state !== "open"} onClick={() => setDialog("review")} type="button">{text.submitReview}</button>
        <button disabled={detail.state !== "open"} onClick={() => setDialog("merge")} type="button">{text.merge}</button>
      </div>
    </>}
    {detail && dialog === "fix" && <PullRequestFixDialog agentName={agentName} conversationTitle={conversationTitle} detail={detail} onClose={() => setDialog(undefined)}
      onSent={(response) => { setDialog(undefined); setSelection(NONE); setNotice(text.sent); onSent(response); }} selection={selection} sessionId={sessionId} />}
    {detail && (dialog === "comment" || dialog === "review" || dialog === "merge") && <PullRequestWriteDialog detail={detail} kind={dialog} failedChecks={failedChecks.length}
      onClose={() => setDialog(undefined)} onDone={(summary) => { setDialog(undefined); setNotice(summary); void read(); }} onStale={() => void read()} sessionId={sessionId} viewerLogin={viewerLogin} />}
  </section>;
}

function Pick({ checked, label, onChange }: { checked: boolean; label: string; onChange: (on: boolean) => void }) {
  return <label className="pr-pick"><input checked={checked} onChange={(event) => onChange(event.target.checked)} type="checkbox" />{label}</label>;
}

function threadPlace(thread: PullRequestReviewThread): string {
  const line = thread.startLine && thread.line && thread.startLine !== thread.line ? `${thread.startLine}-${thread.line}` : thread.line ?? thread.originalLine;
  return line ? `${thread.path}:${line}` : thread.path;
}

function Thread({ onPick, picked, thread }: { onPick?: (on: boolean) => void; picked: boolean; thread: PullRequestReviewThread }) {
  const text = usePullRequestText();
  return <div className={`pr-thread${thread.outdated ? " is-outdated" : ""}`}>
    <div className="pr-thread-head"><code>{threadPlace(thread)}{thread.outdated ? ` · ${text.outdated}` : ""}</code>{onPick && <Pick checked={picked} label={text.handTo} onChange={onPick} />}</div>
    {thread.diffHunk.trim() && <pre>{thread.diffHunk.trim().split("\n").slice(-4).join("\n")}</pre>}
    {thread.comments.map((comment) => <p key={comment.id}><span>{comment.authorLogin} · {new Date(comment.createdAt).toLocaleString()}</span><br />{comment.body}</p>)}
  </div>;
}

function Summary({ detail, failedChecks, pick, renderMarkdown, selection, sessionId }: {
  detail: PullRequestDetail; failedChecks: PullRequestCheck[]; pick: (kind: keyof FixSelection, id: string, on: boolean) => void;
  renderMarkdown: (text: string) => ReactNode; selection: FixSelection; sessionId: string;
}) {
  const text = usePullRequestText();
  return <>
    <div className="pr-section"><strong>{text.description}</strong>
      {detail.body.trim() ? <div className="pr-markdown">{renderMarkdown(detail.body)}</div> : <p>{text.noDescription}</p>}</div>
    <div className="pr-section"><strong>{text.checksLine(detail.checksSummary.failed, detail.checksSummary.total)}</strong>
      {detail.checks.length === 0 ? <p>{text.noChecks}</p> : failedChecks.map((check) => <CheckRow check={check} key={check.id} pick={pick} selection={selection} sessionId={sessionId} number={detail.identity.number} />)}</div>
    {detail.reviewThreads.length > 0 && <div className="pr-section"><strong>{text.threads(detail.reviewThreads.length)}</strong>
      {detail.reviewThreads.map((thread) => <Thread key={thread.id} onPick={(on) => pick("threadIds", thread.id, on)} picked={selection.threadIds.includes(thread.id)} thread={thread} />)}</div>}
    {detail.reviews.some((review) => review.body.trim()) && <div className="pr-section"><strong>{text.reviews}</strong>
      {detail.reviews.filter((review) => review.body.trim()).map((review) => <div className="pr-thread" key={review.id}>
        <div className="pr-thread-head"><span>{review.authorLogin} · {text.reviewState(review.state)}</span><Pick checked={selection.reviewIds.includes(review.id)} label={text.handTo} onChange={(on) => pick("reviewIds", review.id, on)} /></div>
        <p>{review.body}</p></div>)}</div>}
    {detail.comments.length > 0 && <div className="pr-section"><strong>{text.comments}</strong>
      {detail.comments.map((comment) => <div className="pr-thread" key={comment.id}>
        <div className="pr-thread-head"><span>{comment.authorLogin} · {new Date(comment.createdAt).toLocaleString()}</span><Pick checked={selection.commentIds.includes(comment.id)} label={text.handTo} onChange={(on) => pick("commentIds", comment.id, on)} /></div>
        <p>{comment.body}</p></div>)}</div>}
  </>;
}

function CheckRow({ check, number, pick, selection, sessionId }: { check: PullRequestCheck; number: number; pick: (kind: keyof FixSelection, id: string, on: boolean) => void; selection: FixSelection; sessionId: string }) {
  const text = usePullRequestText();
  const said = useServiceWords();
  const [log, setLog] = useState<ReadPullRequestCheckLogResponse>();
  const [failure, setFailure] = useState<string>();
  const bad = failed(check);
  const tail = log?.tail ?? check.failureLogTail;
  async function readLog() {
    setFailure(undefined);
    try { setLog(await callAgentd<ReadPullRequestCheckLogResponse>("git.pr.checkLog", { sessionId, number, checkId: check.id })); }
    catch (cause) { setFailure(said(cause)); }
  }
  return <div className="pr-check">
    <span className={`dot${bad ? " bad" : check.status === "passed" ? "" : " wait"}`} />
    <span>{check.workflowName ? `${check.workflowName} · ${check.name}` : check.name}<small>{text.checkStatus(check.status)}</small></span>
    {bad ? <Pick checked={selection.failedCheckIds.includes(check.id)} label={text.handTo} onChange={(on) => pick("failedCheckIds", check.id, on)} /> : <span />}
    {bad && tail && <pre>{tail}</pre>}
    {bad && (log?.truncated ?? check.failureLogTruncated) && <small className="pr-check-note">{text.logCut}</small>}
    {bad && !tail && check.canReadFailureLog && <button className="text-button pr-check-note" onClick={() => void readLog()} type="button">{text.readLog}</button>}
    {failure && <small className="pr-check-note pr-failure">{failure}</small>}
  </div>;
}

function Checks({ detail, pick, selection, sessionId }: { detail: PullRequestDetail; pick: (kind: keyof FixSelection, id: string, on: boolean) => void; selection: FixSelection; sessionId: string }) {
  const text = usePullRequestText();
  return <div className="pr-section"><strong>{text.checksLine(detail.checksSummary.failed, detail.checksSummary.total)}</strong>
    {detail.checks.length === 0 ? <p>{text.noChecks}</p> : detail.checks.map((check) => <CheckRow check={check} key={check.id} number={detail.identity.number} pick={pick} selection={selection} sessionId={sessionId} />)}
    {detail.checksTruncated && <p>{text.cut}</p>}
  </div>;
}

function Changes({ detail, pick, selection, sessionId }: { detail: PullRequestDetail; pick: (kind: keyof FixSelection, id: string, on: boolean) => void; selection: FixSelection; sessionId: string }) {
  const text = usePullRequestText();
  const said = useServiceWords();
  const [open, setOpen] = useState<string>();
  const [diff, setDiff] = useState<ReadPullRequestDiffResponse>();
  const [failure, setFailure] = useState<string>();
  async function show(path: string) {
    if (open === path) { setOpen(undefined); return; }
    setOpen(path); setDiff(undefined); setFailure(undefined);
    try { setDiff(await callAgentd<ReadPullRequestDiffResponse>("git.pr.diff", { sessionId, number: detail.identity.number, path })); }
    catch (cause) { setFailure(said(cause)); }
  }
  const threadsOf = (path: string) => detail.reviewThreads.filter((thread) => thread.path === path);
  return <div className="pr-section"><strong>{text.files(detail.files.length, detail.changedFiles)}</strong>
    <div className="pr-files">{detail.files.map((file) => <div key={file.path}>
      <button aria-expanded={open === file.path} className="pr-file" onClick={() => void show(file.path)} type="button"><code>{file.path}</code><span><b>+{file.additions}</b> <i>−{file.deletions}</i></span></button>
      {open === file.path && <div className="pr-file-diff">
        {failure ? <p className="pr-failure" role="alert">{failure}</p> : !diff ? <p className="pr-note">{text.readingDiff}</p> : <>
          <DiffContent compact patch={diff.patch} />
          {(diff.hasMore || diff.sourceTruncated) && <p className="pr-note">{text.diffCut}</p>}
        </>}
        {threadsOf(file.path).map((thread) => <Thread key={thread.id} onPick={(on) => pick("threadIds", thread.id, on)} picked={selection.threadIds.includes(thread.id)} thread={thread} />)}
      </div>}
    </div>)}</div>
    {detail.filesTruncated && <p>{text.cut}</p>}
  </div>;
}

/** What is given to the conversation to fix, as the service will word it, then a turn there. */
export function PullRequestFixDialog({ agentName, conversationTitle, detail, onClose, onSent, selection, sessionId }: {
  agentName: string; conversationTitle: string; detail: PullRequestDetail; onClose: () => void;
  onSent: (response: SendPullRequestFixResponse) => void; selection: FixSelection; sessionId: string;
}) {
  const text = usePullRequestText();
  const said = useServiceWords();
  const [note, setNote] = useState("");
  const [preview, setPreview] = useState<PreviewPullRequestFixResponse>();
  const [failure, setFailure] = useState<string>();
  const [sending, setSending] = useState(false);
  const close = useCallback(() => { if (!sending) onClose(); }, [onClose, sending]);
  const dialogRef = useModalBehavior(true, close);
  const params = useMemo<SendPullRequestFixParams>(() => ({ sessionId, number: detail.identity.number, expectedHeadRefOid: detail.identity.headRefOid,
    ...selection, includeAllUnresolvedFeedback: false, prompt: note.trim() || undefined }), [detail, note, selection, sessionId]);
  useEffect(() => {
    let current = true;
    // The words follow the note after a pause, not every key.
    const timer = setTimeout(() => {
      callAgentd<PreviewPullRequestFixResponse>("git.pr.previewFix", params)
        .then((next) => { if (current) { setPreview(next); setFailure(undefined); } }, (cause) => { if (current) setFailure(said(cause)); });
    }, note ? 400 : 0);
    return () => { current = false; clearTimeout(timer); };
  }, [note, params, said]);
  async function send() {
    setSending(true); setFailure(undefined);
    try { onSent(await callAgentd<SendPullRequestFixResponse>("git.pr.sendFix", params)); }
    catch (cause) { setFailure(said(cause)); setSending(false); }
  }
  const items = [
    ...detail.checks.filter((check) => selection.failedCheckIds.includes(check.id)).map((check) => ({ key: `c:${check.id}`, title: text.failedCheck(check.name), detail: check.failureLogTail?.trim().split("\n").at(-1) ?? "" })),
    ...detail.reviewThreads.filter((thread) => selection.threadIds.includes(thread.id)).map((thread) => ({ key: `t:${thread.id}`, title: text.thread(threadPlace(thread)), detail: thread.comments[0] ? `${thread.comments[0].authorLogin} · ${thread.comments[0].body}` : "" })),
    ...detail.reviews.filter((review) => selection.reviewIds.includes(review.id)).map((review) => ({ key: `r:${review.id}`, title: text.reviewBy(review.authorLogin), detail: review.body })),
    ...detail.comments.filter((comment) => selection.commentIds.includes(comment.id)).map((comment) => ({ key: `m:${comment.id}`, title: text.commentBy(comment.authorLogin), detail: comment.body })),
  ];
  return <div className="dialog-backdrop" role="presentation">
    <div aria-labelledby="pr-fix-title" aria-modal="true" className="handoff-dialog pr-dialog" ref={dialogRef} role="dialog" tabIndex={-1}>
      <header className="daily-dialog-heading">
        <div><span className="kicker">{text.fixKicker(detail.identity.number)}</span><h2 id="pr-fix-title">{text.fixTitle(items.length, agentName)}</h2><p>{text.fixIntro(conversationTitle)}</p></div>
        <button aria-label={text.close} className="dialog-close" disabled={sending} onClick={close} title={text.close} type="button"><Icon name="close" size={14} /></button>
      </header>
      <div className="daily-dialog-body">
        <section className="move-block"><strong>{text.fixItems}</strong>
          <ul className="pr-fix-items">{items.map((item) => <li key={item.key}><strong>{item.title}</strong>{item.detail && <small>{item.detail}</small>}</li>)}</ul></section>
        <label className="compact-field pr-note-field"><span>{text.note}</span><textarea disabled={sending} maxLength={8000} onChange={(event) => setNote(event.target.value)} rows={2} value={note} /></label>
        <section className="move-block"><strong>{text.willSend}</strong>
          {preview ? <pre className="pr-fix-preview">{preview.prompt}</pre> : !failure && <p className="daily-help">{text.reading}</p>}
          <small>{text.freshnessNote(short(detail.identity.headRefOid))}</small></section>
        {failure && <p className="move-failure" role="alert">{failure}</p>}
      </div>
      <footer className="daily-dialog-footer">
        <button className="button ghost" disabled={sending} onClick={close} type="button">{text.cancel}</button>
        <button className="button primary" disabled={sending || !preview} onClick={() => void send()} type="button">{sending ? text.sending : text.send}</button>
      </footer>
    </div>
  </div>;
}

/** GitHub's own decisions: a comment, a review, a merge, each said as what it does before it does it. */
export function PullRequestWriteDialog({ detail, failedChecks, kind, onClose, onDone, onStale, sessionId, viewerLogin }: {
  detail: PullRequestDetail; failedChecks: number; kind: "comment" | "review" | "merge"; onClose: () => void;
  onDone: (summary: string) => void; onStale: () => void; sessionId: string; viewerLogin?: string;
}) {
  const text = usePullRequestText();
  const said = useServiceWords();
  const [body, setBody] = useState("");
  const [event, setEvent] = useState<PullRequestReviewEvent>("comment");
  const [method, setMethod] = useState<PullRequestMergeMethod>("merge");
  const [working, setWorking] = useState(false);
  const [failure, setFailure] = useState<string>();
  const close = useCallback(() => { if (!working) onClose(); }, [onClose, working]);
  const dialogRef = useModalBehavior(true, close);
  const head = detail.identity.headRefOid;
  const base = { sessionId, number: detail.identity.number, expectedHeadRefOid: head, confirmed: true };
  const needsBody = kind === "comment" || (kind === "review" && event !== "approve");
  async function run() {
    setWorking(true); setFailure(undefined);
    try {
      const response = kind === "comment" ? await callAgentd<CommentPullRequestResponse>("git.pr.comment", { ...base, body })
        : kind === "review" ? await callAgentd<ReviewPullRequestResponse>("git.pr.review", { ...base, event, body: body.trim() || undefined })
        : await callAgentd<MergePullRequestResponse>("git.pr.merge", { ...base, method });
      onDone(text.done(response.summary));
    } catch (cause) {
      setWorking(false);
      setFailure(said(cause));
      // The head moved since it was shown: read it again before anything is decided on it.
      if (/-32043/.test(words(cause))) onStale();
    }
  }
  return <div className="dialog-backdrop" role="presentation">
    <div aria-labelledby="pr-write-title" aria-modal="true" className="handoff-dialog pr-dialog" ref={dialogRef} role="dialog" tabIndex={-1}>
      <header className="daily-dialog-heading">
        <div><span className="kicker">{text.onGithub(detail.identity.number)}</span>
          <h2 id="pr-write-title">{kind === "comment" ? text.commentTitle : kind === "review" ? text.reviewTitle : text.mergeTitle(detail.identity.baseRefName)}</h2>
          <p>{kind === "comment" ? text.commentIntro(viewerLogin) : kind === "review" ? text.reviewIntro(viewerLogin) : text.mergeIntro(detail.identity.headRefName, detail.changedFiles, detail.additions, detail.deletions, detail.identity.baseRefName)}</p></div>
        <button aria-label={text.close} className="dialog-close" disabled={working} onClick={close} title={text.close} type="button"><Icon name="close" size={14} /></button>
      </header>
      <div className="daily-dialog-body">
        {kind === "review" && <div className="pr-choice" role="radiogroup">{(["comment", "approve", "request_changes"] as const).map((each) => <label className={event === each ? "is-selected" : ""} key={each}>
          <input checked={event === each} name="pr-review-event" onChange={() => setEvent(each)} type="radio" /><span><strong>{text.events[each][0]}</strong><small>{text.events[each][1]}</small></span></label>)}</div>}
        {kind === "merge" && <div className="pr-choice" role="radiogroup">{(["merge", "squash", "rebase"] as const).map((each) => <label className={method === each ? "is-selected" : ""} key={each}>
          <input checked={method === each} name="pr-merge-method" onChange={() => setMethod(each)} type="radio" /><span><strong>{text.methods[each][0]}</strong>{text.methods[each][1] && <small>{text.methods[each][1]}</small>}</span></label>)}</div>}
        {kind !== "merge" && <label className="compact-field pr-note-field"><span>{kind === "comment" ? text.commentBody : text.reviewBody}</span><textarea disabled={working} maxLength={60000} onChange={(change) => setBody(change.target.value)} rows={4} value={body} /></label>}
        <p className="daily-help">{kind === "merge" ? text.mergeNote(short(head), failedChecks) : kind === "review" ? text.reviewNote(short(head)) : ""}</p>
        {failure && <p className="move-failure" role="alert">{failure}</p>}
      </div>
      <footer className="daily-dialog-footer">
        <button className="button ghost" disabled={working} onClick={close} type="button">{text.cancel}</button>
        <button className="button primary" disabled={working || (needsBody && !body.trim())} onClick={() => void run()} type="button">
          {kind === "comment" ? (working ? text.posting : text.post) : kind === "review" ? (working ? text.submitting : text.submit) : (working ? text.merging : text.mergeButton)}
        </button>
      </footer>
    </div>
  </div>;
}

/**
 * The pull request of the branch a conversation is on, for a line in the
 * Changes panel: read once per branch and head, as the remote line is.
 */
export function usePullRequestOfBranch(sessionId: string, branch: string | undefined, head: string | undefined, enabled: boolean) {
  const [found, setFound] = useState<PullRequestSummary>();
  useEffect(() => {
    setFound(undefined);
    if (!enabled || !branch) return;
    let current = true;
    callAgentd<ListPullRequestsResponse>("git.pr.list", { sessionId })
      .then((listing) => { if (current && listing?.available) setFound(listing.pullRequests?.find((row) => row.number === listing.currentBranchPullRequest)); }, () => undefined);
    return () => { current = false; };
  }, [branch, enabled, head, sessionId]);
  return found;
}
