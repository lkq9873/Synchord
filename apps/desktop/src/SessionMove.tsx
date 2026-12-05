import { useCallback, useEffect, useRef, useState } from "react";

import { canReceive, sameCommit, shortCommit, type ConversationPlace } from "./conversationPlace";
import type { CreateManagedWorktreeResponse } from "./generated/CreateManagedWorktreeResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetGitStatusResponse } from "./generated/GetGitStatusResponse";
import type { GitFileChange } from "./generated/GitFileChange";
import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { ManagedWorktree } from "./generated/ManagedWorktree";
import type { MoveSessionParams } from "./generated/MoveSessionParams";
import type { PreviewSessionMoveParams } from "./generated/PreviewSessionMoveParams";
import type { RestoreWorktreeParams } from "./generated/RestoreWorktreeParams";
import type { SessionMoveOperation } from "./generated/SessionMoveOperation";
import type { SessionMovePreview } from "./generated/SessionMovePreview";
import type { WorktreeArchiveResult } from "./generated/WorktreeArchiveResult";
import { Icon } from "./Icon";
import { useLocale } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { useRelocationText, type RelocationText } from "./relocationText";
import { callAgentd, listenAgentdNotifications } from "./rpc";
import { serviceMessage } from "./serviceText";

/** Where a move goes: a worktree there is, one made for it, or back to the main checkout. */
export type MoveDestination =
  | { kind: "worktree"; worktree: ManagedWorktree }
  | { kind: "new" }
  | { kind: "primary" };

/** Changes listed before "N more". */
const SHOWN_CHANGES = 8;

const words = (cause: unknown) => cause instanceof Error ? cause.message : String(cause);

/**
 * A refusal in the reader's language, a conversation it names by its title
 * rather than its id.
 */
export function useMoveReason(sessions: readonly DurableSession[]) {
  const locale = useLocale();
  return useCallback((reason: string) => {
    const named = reason.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (id) => {
      const saved = sessions.find((session) => session.sessionId === id);
      return saved?.title ? `「${saved.title}」` : id;
    });
    return serviceMessage(locale, named);
  }, [locale, sessions]);
}

function changeKind(change: GitFileChange, text: RelocationText): string {
  if (change.kind === "untracked") return text.untracked;
  if (change.staged && change.unstaged) return text.stagedAndUnstaged;
  return change.staged ? text.staged : text.unstaged;
}

/**
 * The review before a conversation moves between the main checkout and a
 * managed worktree, then the move: what it goes from and to, the
 * changes that go with it, a checkout left detached, the turn it stops, and
 * the service's refusals as it says them. A new worktree is made first and
 * removed again if the move is cancelled. The move itself never adds a turn;
 * its phases come as `session.move.changed`.
 */
export function SessionMoveDialog({ agentName, destination, onClose, onMoved, place, sessionId, sessions }: {
  agentName: string;
  destination: MoveDestination;
  onClose: () => void;
  onMoved: (operation: SessionMoveOperation) => void;
  place: Extract<ConversationPlace, { kind: "primary" | "worktree" }>;
  sessionId: string;
  sessions: readonly DurableSession[];
}) {
  const text = useRelocationText();
  const reasonText = useMoveReason(sessions);
  const listing = place.listing;
  const [made, setMade] = useState<ManagedWorktree>();
  const [branch, setBranch] = useState("");
  const [step, setStep] = useState<"name" | "review">(destination.kind === "new" ? "name" : "review");
  const [preview, setPreview] = useState<SessionMovePreview>();
  const [changes, setChanges] = useState<GitFileChange[]>([]);
  const [sourceBranch, setSourceBranch] = useState<string>();
  const [failure, setFailure] = useState<string>();
  const [working, setWorking] = useState<"reading" | "making" | "moving" | "removing">();
  const [phase, setPhase] = useState<string>();
  const [include, setInclude] = useState<string[]>([]);
  const busy = working !== undefined;

  const target = destination.kind === "primary" ? { path: listing.repositoryPath, branch: undefined as string | undefined }
    : destination.kind === "worktree" ? { path: destination.worktree.workspacePath, branch: destination.worktree.branch }
    : made ? { path: made.workspacePath, branch: made.branch } : undefined;
  // Ignored files go only from the main checkout, as its `.worktreeinclude` names them.
  const candidates = place.kind === "primary" ? listing.worktreeincludePaths : [];

  const read = useCallback(async (path: string, chosen: string[]) => {
    setWorking("reading"); setFailure(undefined);
    try {
      const params: PreviewSessionMoveParams = { sessionId, targetPath: path, includeIgnoredPaths: chosen };
      const [next, status] = await Promise.all([
        callAgentd<SessionMovePreview>("session.move.preview", params),
        callAgentd<GetGitStatusResponse>("git.status", { sessionId }).catch(() => undefined),
      ]);
      setPreview(next);
      // An untracked folder comes with the files in it; the files are what goes.
      const listed = status?.changes ?? [];
      setChanges(listed.filter((change) => !listed.some((other) => other !== change && other.path.startsWith(`${change.path.replace(/\/$/, "")}/`))));
      setSourceBranch(status?.branch);
    } catch (cause) {
      setPreview(undefined);
      setFailure(words(cause));
    } finally { setWorking(undefined); }
  }, [sessionId]);

  useEffect(() => {
    if (step === "review" && target) void read(target.path, include);
    // Read again only for a new destination; the ignored files ask by their own press.
  }, [step, target?.path]);

  // A new worktree made for this move goes again when the move does not happen.
  const close = useCallback(async () => {
    if (working === "moving" || working === "removing") return;
    if (made) {
      setWorking("removing");
      try {
        const current = await callAgentd<ListManagedWorktreesResponse>("git.worktree.list", { workspacePath: listing.repositoryPath });
        const still = current.worktrees.find((worktree) => worktree.id === made.id);
        if (still) await callAgentd("git.worktree.remove", { id: still.id, expectedRevision: still.revision, deleteBranch: true });
      } catch (cause) {
        setWorking(undefined);
        setFailure(reasonText(words(cause)));
        setMade(undefined);
        return;
      }
    }
    onClose();
  }, [listing.repositoryPath, made, onClose, reasonText, working]);
  const dialogRef = useModalBehavior(true, () => void close());

  async function make() {
    setWorking("making"); setFailure(undefined);
    try {
      // The repository as it is now: the listing the menu read may be older.
      const current = await callAgentd<ListManagedWorktreesResponse>("git.worktree.list", { workspacePath: listing.repositoryPath });
      const response = await callAgentd<CreateManagedWorktreeResponse>("git.worktree.create", {
        workspacePath: listing.repositoryPath, expectedRepositoryRevision: current.repositoryRevision, branch: branch.trim(), source: "ref",
      });
      setMade(response.worktree);
      setStep("review");
      setWorking(undefined);
    } catch (cause) {
      setWorking(undefined);
      setFailure(reasonText(words(cause)));
    }
  }

  async function move() {
    if (!preview || !target) return;
    setWorking("moving"); setFailure(undefined); setPhase("prepared");
    const stop = await listenAgentdNotifications((event) => {
      if (event.method !== "session.move.changed") return;
      const operation = event.params as SessionMoveOperation;
      if (operation.sessionId === sessionId) setPhase(operation.phase);
    }).catch(() => undefined);
    try {
      const params: MoveSessionParams = { sessionId, targetPath: target.path, expectedRevision: preview.revision, interrupt: preview.requiresInterrupt, includeIgnoredPaths: include };
      const operation = await callAgentd<SessionMoveOperation>("session.move", params);
      onMoved(operation);
    } catch (cause) {
      setWorking(undefined); setPhase(undefined);
      setFailure(reasonText(words(cause)));
    } finally { stop?.(); }
  }

  function toggle(path: string, on: boolean) {
    const next = on ? [...include, path] : include.filter((each) => each !== path);
    setInclude(next);
    if (target) void read(target.path, next);
  }

  const backward = destination.kind === "primary";
  const sourceHead = place.kind === "worktree" ? place.worktree.head : listing.workspaceHead;
  const blocked = preview ? preview.blockedReasons : [];

  return <div className="dialog-backdrop" role="presentation">
    <div aria-labelledby="session-move-title" aria-modal="true" className="handoff-dialog session-move-dialog" ref={dialogRef} role="dialog" tabIndex={-1}>
      <header className="daily-dialog-heading">
        <div>
          <span className="kicker">{backward ? text.kickerBack(agentName) : text.kickerTo(agentName)}</span>
          <h2 id="session-move-title">{step === "name" ? text.newTitle : backward ? text.titleBack : text.titleTo(target?.branch ?? "")}</h2>
          <p>{text.intro(agentName)}</p>
        </div>
        <button aria-label={text.close} className="dialog-close" disabled={working === "moving" || working === "removing"} onClick={() => void close()} title={text.close} type="button"><Icon name="close" size={14} /></button>
      </header>
      <div className="daily-dialog-body">
        {step === "name" ? <>
          <label className="compact-field"><span>{text.branch}</span>
            <input autoFocus disabled={busy} onChange={(event) => setBranch(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter" && branch.trim() && !busy) void make(); }} placeholder={text.branchPlaceholder} spellCheck={false} value={branch} />
          </label>
          <p className="daily-help">{text.newNote(shortCommit(listing.workspaceHead))}</p>
        </> : <>
          {made && <p className="daily-help" role="note">{text.createdNote(made.branch)}</p>}
          <div className="move-route">
            <div className="move-end">
              <span>{text.from}</span>
              <strong>{place.kind === "worktree" ? text.inWorktree(place.worktree.branch) : text.primary}</strong>
              <small title={place.kind === "worktree" ? place.worktree.workspacePath : listing.repositoryPath}>{place.kind === "worktree" ? place.worktree.workspacePath : listing.repositoryPath}</small>
              <small>{[place.kind === "worktree" ? place.worktree.branch : listing.workspaceBranch ?? sourceBranch, shortCommit(sourceHead)].filter(Boolean).join(" · ")}</small>
            </div>
            <span aria-hidden="true" className="move-arrow">→</span>
            <div className="move-end">
              <span>{text.to}</span>
              <strong>{backward ? text.primary : text.inWorktree(target?.branch ?? "")}</strong>
              <small title={target?.path}>{target?.path}</small>
              {preview && <small className={preview.detachesTarget ? undefined : "plain"}>{preview.detachesTarget ? [preview.targetBranch?.replace(/^refs\/heads\//, ""), shortCommit(preview.targetHead)].filter(Boolean).join(" · ") : text.sameCommit(shortCommit(preview.targetHead))}</small>}
            </div>
          </div>
          {preview?.detachesTarget && <div className="move-warn" role="note">
            <strong>{text.detachedTitle(backward ? text.primary : text.inWorktree(target?.branch ?? ""), shortCommit(preview.sourceHead))}</strong>
            {text.detachedBody(sourceBranch ?? (place.kind === "worktree" ? place.worktree.branch : shortCommit(preview.sourceHead)), preview.targetBranch?.replace(/^refs\/heads\//, "") ?? target?.branch ?? shortCommit(preview.targetHead))}
          </div>}
          {preview && <section className="move-block">
            <strong>{changes.length ? text.files(changes.length) : text.noFiles}</strong>
            {changes.length > 0 && <ul>{changes.slice(0, SHOWN_CHANGES).map((change) => <li key={change.path}><code>{change.path}</code><em>{changeKind(change, text)}</em></li>)}
              {changes.length > SHOWN_CHANGES && <li className="is-more"><em>{text.more(changes.length - SHOWN_CHANGES)}</em></li>}</ul>}
            {changes.length > 0 && <small>{text.filesNote}</small>}
            {place.kind === "primary" && (candidates.length > 0
              ? <fieldset className="move-ignored" disabled={busy}><legend>{text.ignored}</legend>
                {candidates.map((path) => <label key={path}><input checked={include.includes(path)} onChange={(event) => toggle(path, event.target.checked)} type="checkbox" /><code>{path}</code></label>)}
                <small>{text.ignoredNote}</small></fieldset>
              : <small>{text.ignoredNone}</small>)}
          </section>}
          {preview && <section className="move-block">
            <strong>{text.during}</strong>
            <ul className="plain">
              {preview.requiresInterrupt && <li>{text.interrupt(agentName)}</li>}
              <li>{text.effects(agentName)}</li>
            </ul>
          </section>}
          {blocked.length > 0 && <section className="move-block move-blocked" role="alert"><strong>{text.blocked}</strong>
            <ul className="plain">{blocked.map((reason) => <li key={reason}>{reasonText(reason)}</li>)}</ul></section>}
          {working === "reading" && !preview && <p className="daily-help">{text.reading}</p>}
        </>}
        {failure && <p className="move-failure" role="alert">{step === "review" && !preview ? reasonText(failure) : failure}</p>}
      </div>
      <footer className="daily-dialog-footer">
        {working === "moving" ? <span className="move-phase" role="status">{text.phase(phase ?? "prepared")}</span>
          : working === "removing" ? <span className="move-phase" role="status">{text.removing}</span> : null}
        {step === "review" && failure && !busy && <button className="button ghost" onClick={() => target && void read(target.path, include)} type="button">{text.readAgain}</button>}
        <button className="button ghost" disabled={working === "moving" || working === "removing"} onClick={() => void close()} type="button">{text.cancel}</button>
        {step === "name"
          ? <button className="button primary" disabled={busy || !branch.trim()} onClick={() => void make()} type="button">{working === "making" ? text.creating : text.next}</button>
          : <button className="button primary" disabled={busy || !preview || blocked.length > 0} onClick={() => void move()} type="button">{preview?.requiresInterrupt ? text.stopAndMove : backward ? text.moveBackButton : text.move}</button>}
      </footer>
    </div>
  </div>;
}

/** The conversation's move that has not finished, where its composer was, and the way on. */
export function UnfinishedMoveNotice({ agentName, onError, onFinished, operation, place, sessions }: {
  agentName: string;
  onError: (cause: unknown) => void;
  onFinished: (operation: SessionMoveOperation) => void;
  operation: SessionMoveOperation;
  /** The conversation's place, to name the folder it moved to by its branch. */
  place?: ConversationPlace;
  sessions: readonly DurableSession[];
}) {
  const text = useRelocationText();
  const reasonText = useMoveReason(sessions);
  const [working, setWorking] = useState<"recovering" | "releasing">();
  const [confirming, setConfirming] = useState(false);
  const mounted = useRef(true);
  useEffect(() => () => { mounted.current = false; }, []);
  const worktree = place?.listing.worktrees.find((each) => each.workspacePath === operation.targetPath);
  const where = place && operation.targetPath === place.listing.repositoryPath ? text.inPrimary : worktree ? text.inWorktree(worktree.branch) : operation.targetPath;
  const committed = operation.phase === "committed";
  const lead = !operation.error ? text.unfinishedCrash(where)
    : committed ? text.unfinishedCommitted(agentName, where)
    : operation.phase === "binding" ? text.unfinishedBinding(agentName, where)
    : text.unfinishedApplying(where);

  // Finishing goes on from where it stopped; giving up ends it where it stands.
  async function run(method: "session.move.recover" | "session.move.release") {
    setWorking(method === "session.move.recover" ? "recovering" : "releasing");
    try {
      const next = await callAgentd<SessionMoveOperation>(method, { operationId: operation.operationId });
      onFinished(next);
    } catch (cause) {
      onError(new Error(reasonText(words(cause))));
    } finally { if (mounted.current) { setWorking(undefined); setConfirming(false); } }
  }
  const releaseWords = committed ? text.releaseCommitted(where, agentName) : operation.phase === "binding" ? text.releaseBinding(where) : text.releaseApplying;

  return <div className="move-notice" role="alert">
    <strong>{text.unfinishedTitle}</strong>
    <p>{lead}</p>
    {operation.error && <pre>{reasonText(operation.error)}</pre>}
    <p>{committed ? text.unfinishedOwner : text.unfinishedResume}</p>
    {confirming && <p className="move-release-words" role="note">{releaseWords}</p>}
    <div>
      {confirming
        ? <><button className="button ghost" disabled={Boolean(working)} onClick={() => setConfirming(false)} type="button">{text.cancel}</button>
          <button className="button" disabled={Boolean(working)} onClick={() => void run("session.move.release")} type="button">{working === "releasing" ? text.releasing : text.releaseConfirm}</button></>
        : <button className="button ghost" disabled={Boolean(working)} onClick={() => setConfirming(true)} type="button">{text.release}</button>}
      {!confirming && <button className="button primary" disabled={Boolean(working)} onClick={() => void run("session.move.recover")} type="button">{working === "recovering" ? text.recovering : text.recover}</button>}
    </div>
  </div>;
}

/** A conversation whose worktree was archived since, where its composer was, and the way back. */
export function ArchivedWorktreeNotice({ onError, onRestored, sessions, worktree }: {
  onError: (cause: unknown) => void;
  onRestored: (result: WorktreeArchiveResult) => void;
  sessions: readonly DurableSession[];
  worktree: ManagedWorktree;
}) {
  const text = useRelocationText();
  const reasonText = useMoveReason(sessions);
  const [working, setWorking] = useState(false);
  const archive = worktree.archive;

  async function restore() {
    if (!archive) return;
    setWorking(true);
    try {
      const params: RestoreWorktreeParams = { id: worktree.id, expectedRevision: archive.revision };
      onRestored(await callAgentd<WorktreeArchiveResult>("git.worktree.restore", params));
    } catch (cause) {
      onError(new Error(reasonText(words(cause))));
    } finally { setWorking(false); }
  }

  return <div className="move-notice" role="status">
    <strong>{text.archivedTitle}</strong>
    <p>{text.archivedBody(worktree.branch, shortCommit(worktree.head))}</p>
    <div><button className="button primary" disabled={working || !archive} onClick={() => void restore()} type="button">{working ? text.restoring : text.restoreWorktree}</button></div>
  </div>;
}

/**
 * The worktrees the conversation in view can move to from the main checkout,
 * and a new one, in place of its sidebar row menu's own items: each says
 * whether it can take the conversation or why not. They sat beside the title
 * as a chip until the user had it put away: shown on every Git
 * conversation, it stood there for a move rarely made. From a worktree the one
 * place is the main checkout, and the row menu opens that review directly.
 */
export function MoveChoices({ onBack, onMove, place }: {
  onBack: () => void;
  onMove: (destination: MoveDestination) => void;
  place: Extract<ConversationPlace, { kind: "primary" }>;
}) {
  const text = useRelocationText();
  const listing = place.listing;
  const head = shortCommit(listing.workspaceHead);
  const dirty = listing.stagedPaths.length + listing.unstagedPaths.length + listing.untrackedPaths.length;
  return <div aria-label={text.moveToWorktree} className="move-choices" role="group">
    <button aria-label={text.back} className="move-back" onClick={onBack} title={text.back} type="button"><Icon name="chevron" size={12} /><span>{text.moveToWorktree}</span></button>
    <small className="move-now" title={listing.repositoryPath}>{text.nowPrimary} · {text.placeDetail(listing.workspaceBranch ?? head, head, dirty)}</small>
    {moveChoices(place).map(({ available, destination, worktree }) => {
      const detail = destination.kind === "new" ? text.newWorktreeDetail(head)
        : !worktree ? ""
        : worktree.sessionIds.length > 0 ? text.worktreeBusy
        : available ? text.worktreeClean(sameCommit(worktree.head, listing.workspaceHead))
        : text.worktreeDirty;
      return <button className="place-choice" disabled={!available} key={destination.kind === "worktree" ? destination.worktree.id : destination.kind} onClick={() => onMove(destination)} type="button">
        <Icon name={destination.kind === "new" ? "plus" : "fork"} size={14} />
        <span>
          <strong>{destination.kind === "worktree" ? destination.worktree.branch : text.newWorktree}</strong>
          {detail && <small>{detail}</small>}
        </span>
      </button>;
    })}
  </div>;
}

/** The places a conversation can go from where it is, for a menu of them. */
export function moveChoices(place: ConversationPlace): { destination: MoveDestination; worktree?: ManagedWorktree; available: boolean }[] {
  if (place.kind === "worktree") return [{ destination: { kind: "primary" }, available: true }];
  if (place.kind !== "primary") return [];
  return [
    ...place.worktrees.map((worktree) => ({ destination: { kind: "worktree", worktree } as MoveDestination, worktree, available: canReceive(worktree) && worktree.sessionIds.length === 0 })),
    { destination: { kind: "new" }, available: !place.listing.worktreeincludeError },
  ];
}
