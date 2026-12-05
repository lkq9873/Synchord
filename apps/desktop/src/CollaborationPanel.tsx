import { useState } from "react";

import { DiffContent } from "./DiffContent";
import { Icon } from "./Icon";
import { canAdopt, canDiscard, canGather, changeTotals, currentReviewRound, findingsLeft, gatheringInFlight, isMemberActive, isRunActive, isRunSettled, memberProgress, rankedMembers, reviewRounds, runKind, speakingTurn, type CollaborationRuns } from "./collaborationRuns";
import { useCollaborationText, type CollaborationText } from "./collaborationText";
import type { AgentKind } from "./generated/AgentKind";
import type { CollaborationRun } from "./generated/CollaborationRun";
import type { RunAgent } from "./generated/RunAgent";
import type { RunMember } from "./generated/RunMember";
import { useLocale } from "./locale";
import { rpcFailure } from "./reviewPresentation";
import { serviceMessage } from "./serviceText";
import type { AgentChoice, RenderAvatar } from "./SessionTeamPanel";

type Operations = Pick<CollaborationRuns, "stop" | "judge" | "resume" | "retryReview" | "adopt" | "discard" | "gather"> & Partial<Pick<CollaborationRuns, "deleteRun">>;

/** agentd's code for a member whose files changed after its evidence was taken. */
const EVIDENCE_CHANGED = -32003;

/**
 * The panel's Collaboration tab: the service's runs in this project, those
 * at work first, each with its members, its checks, the judge's ranking in
 * the judge's own words, and the presses a run takes -- judge now, stop,
 * resume, adopt one version, discard the worktrees; an ended competition's versions gathered by a press, and a
 * discussion's small card that opens it in the middle. Every state here is the service's record as
 * `run.changed` last carried it; nothing is inferred beyond it. Runs at work
 * in other projects follow under their project's name, so a run at work is
 * never out of sight (checklist 00.27).
 */
export function CollaborationPanel({ runs, elsewhere = [], placeName = (path) => path, connected, agentName, renderAvatar, onOpenConversation, onOpenDiscussion, operations, agents = [], readOnlyAgents = [] }: {
  runs: readonly CollaborationRun[];
  /** Runs at work in other projects. */
  elsewhere?: readonly CollaborationRun[];
  /** What a run's folder is called: its project's name where it is one. */
  placeName?: (path: string) => string;
  connected: boolean;
  agentName: (agent: AgentKind) => string;
  renderAvatar?: RenderAvatar;
  onOpenConversation: (sessionId: string) => void;
  onOpenDiscussion?: (runId: string) => void;
  operations: Operations;
  /** The Agents and their catalogs, for choosing who gathers. */
  agents?: readonly AgentChoice[];
  /** Those the service holds to reading: only they gather. */
  readOnlyAgents?: readonly AgentKind[];
}) {
  const text = useCollaborationText();
  const active = runs.filter(isRunActive);
  // Ended and still to decide on, then folded what has nothing left to decide.
  const ended = runs.filter((run) => !isRunActive(run) && !isRunSettled(run));
  const settled = runs.filter(isRunSettled);
  const places = [...new Set(elsewhere.map((run) => run.workspacePath))];
  if (runs.length === 0 && places.length === 0) return <section aria-label={text.tab} className="collab-panel"><p className="collab-empty">{text.empty}</p></section>;
  const gatherers = agents.filter((choice) => readOnlyAgents.includes(choice.id) && (choice.models?.length ?? 0) > 0);
  const card = (run: CollaborationRun) => <RunCard agentName={agentName} connected={connected} gatherers={gatherers} key={run.runId} onOpenConversation={onOpenConversation}
    onOpenDiscussion={onOpenDiscussion} operations={operations} renderAvatar={renderAvatar} run={run} text={text} />;
  return <section aria-label={text.tab} className="collab-panel">
    {runs.length === 0 && <p className="collab-empty">{text.empty}</p>}
    {active.length > 0 && <div className="collab-section"><h4>{text.inProgress}</h4>{active.map(card)}</div>}
    {ended.length > 0 && <div className="collab-section"><h4>{text.finished}</h4>{ended.map(card)}</div>}
    {settled.length > 0 && <details className="collab-section collab-history"><summary>{text.history(settled.length)}</summary>{settled.map(card)}</details>}
    {places.map((path) => <div className="collab-section" key={path}><h4>{text.inProgressIn(placeName(path))}</h4>{elsewhere.filter((run) => run.workspacePath === path).map(card)}</div>)}
  </section>;
}

function memberWord(member: RunMember, text: CollaborationText): string {
  return member.check && !isMemberActive(member) ? text.checkStatus[member.check.status] : text.memberStatus[member.status];
}

function memberTone(member: RunMember): string {
  if (member.check?.status === "passed") return "is-good";
  if (member.check) return "is-bad";
  if (member.status === "failed") return "is-bad";
  return isMemberActive(member) ? "is-working" : "";
}

function RunCard({ run, text, connected, agentName, renderAvatar, onOpenConversation, onOpenDiscussion, operations, gatherers }: {
  run: CollaborationRun;
  text: CollaborationText;
  connected: boolean;
  agentName: (agent: AgentKind) => string;
  renderAvatar?: RenderAvatar;
  onOpenConversation: (sessionId: string) => void;
  onOpenDiscussion?: (runId: string) => void;
  operations: Operations;
  gatherers: readonly AgentChoice[];
}) {
  const locale = useLocale();
  const [pending, setPending] = useState<string>();
  const [failure, setFailure] = useState<{ message: string; code?: number }>();
  const [shownChanges, setShownChanges] = useState<string>();

  async function act(key: string, operation: () => Promise<unknown>, confirm?: string) {
    if (confirm && !globalThis.confirm(confirm)) return;
    setPending(key);
    setFailure(undefined);
    try {
      await operation();
    } catch (cause) {
      const failed = rpcFailure(cause instanceof Error ? cause.message : String(cause));
      setFailure({ message: text.operationFailed(serviceMessage(locale, failed.message)), code: failed.code });
    } finally {
      setPending(undefined);
    }
  }

  const busy = Boolean(pending) || !connected;
  const button = (key: string, label: string, operation: () => Promise<unknown>, options: { primary?: boolean; confirm?: string; title?: string } = {}) =>
    <button className={options.primary ? "collab-adopt" : "collab-ghost"} disabled={busy} key={key} onClick={() => void act(key, operation, options.confirm)} title={options.title} type="button">{label}</button>;
  // At work the badge says how each member stands; in a ranking the name is plain and its check word carries the colour.
  const memberBadge = (member: RunMember, word?: string, toned = true) => <button className={`collab-badge ${toned ? memberTone(member) : ""}`} disabled={!member.sessionId} key={member.memberId}
    onClick={() => member.sessionId && onOpenConversation(member.sessionId)} title={text.openConversation(agentName(member.selection.agent))} type="button">
    {renderAvatar?.(member.selection.agent, 14)}<span>{agentName(member.selection.agent)}{word ? ` · ${word}` : ""}</span>
  </button>;
  const details = (member: RunMember) => <>
    {member.lastMessage && <details className="collab-detail"><summary>{text.lastMessage}</summary><div>{member.lastMessage}</div></details>}
    {member.check && <details className="collab-detail"><summary>{text.checkOutput}</summary><pre>{[member.check.stdoutTail, member.check.stderrTail].filter(Boolean).join("\n")}</pre></details>}
  </>;
  const changes = (member: RunMember) => {
    const totals = changeTotals(member.changes);
    const open = shownChanges === member.memberId;
    return <>
      <small className="collab-changes">
        {totals.files ? text.changed(totals.files, totals.added, totals.removed) : text.noChanges}
        {totals.files > 0 && <> · <button className="text-button" onClick={() => setShownChanges(open ? undefined : member.memberId)} type="button">{open ? text.hideChanges : text.viewChanges}</button></>}
      </small>
      {open && <>
        <div className="collab-diff">
          {member.changes.diff ? <DiffContent compact patch={member.changes.diff} /> : <p>{text.noChanges}</p>}
          {member.changes.diffTruncated && <small>{text.diffCut(Math.round(member.changes.diff.length / 1024))}</small>}
        </div>
        {details(member)}
      </>}
    </>;
  };
  const adopted = run.adoption ? run.members.find((member) => member.memberId === run.adoption!.memberId) : undefined;
  const adoption = run.adoption && adopted && <div className="collab-adopted" role="status">
    <Icon name="check" size={14} /><span>{text.adoptedSummary(agentName(adopted.selection.agent), run.adoption.merge.changed.length)}</span>
    {run.adoption.merge.conflicts.length > 0 && <small>{text.conflicts(run.adoption.merge.conflicts.join(", "))}</small>}
    {(run.adoption.merge.unmerged?.length ?? 0) > 0 && <small>{text.unmerged(run.adoption.merge.unmerged!.join(", "))}</small>}
  </div>;
  const trouble = <>
    {failure && <p className="collab-problem" role="alert">{failure.message}</p>}
    {run.detail && !isRunActive(run) && run.status !== "completed" && <p className="collab-detail-line">{run.detail}</p>}
  </>;
  const resumable = run.status === "interrupted" || run.status === "stopped" || failure?.code === EVIDENCE_CHANGED;
  const endButtons = <>
    {resumable && canDiscard(run) && button("resume", text.resume, () => operations.resume(run.runId), { title: text.resumeHint })}
    {canDiscard(run) && button("discard", run.adoption ? text.removeWorktrees : runKind(run) === "review" ? text.discard : text.discardAll, () => operations.discard(run.runId), { confirm: text.discardConfirm })}
    {operations.deleteRun && !isRunActive(run) && button("delete", text.deleteRun, async () => {
      const outcome = await operations.deleteRun!(run.runId);
      if (!outcome.deleted) {
        const first = outcome.remaining.find((item) => item.reason) ?? outcome.remaining[0];
        throw new Error(text.deleteIncomplete(outcome.remaining.length, first ? serviceMessage(locale, first.reason) : ""));
      }
    }, { confirm: text.deleteConfirm })}
  </>;
  const endActions = <div className="collab-actions">{endButtons}</div>;

  if (runKind(run) === "discussion" && run.discussion) {
    const speaking = speakingTurn(run);
    const speaker = speaking && run.members.find((member) => member.memberId === speaking.memberId);
    const said = run.discussion.turns.filter((turn) => turn.reply !== null).length;
    return <article className={`collab-run is-${run.status}`}>
      <header className="collab-run-head">
        <span aria-hidden="true" className="collab-glyph is-small"><Icon name="discussion" size={17} /></span>
        <strong>{text.discussion}</strong>
        <em>{run.status === "running" ? speaker ? text.discussionSpeaking(agentName(speaker.selection.agent)) : text.discussionWaiting
          : text[run.status === "discarded" ? "discarded" : run.status === "failed" ? "failed" : run.status === "interrupted" ? "interrupted" : "stopped"]}</em>
      </header>
      <p className="collab-task">{run.task}</p>
      <div className="collab-badges">{run.members.map((member) => memberBadge(member, undefined, false))}</div>
      {said > 0 && <p className="collab-facts">{text.contributions(said)}</p>}
      {/* What a member changed in its worktree, to adopt once the discussion is stopped. */}
      {!isRunActive(run) && run.members.filter((member) => changeTotals(member.changes).files > 0).map((member) => <div className="collab-discussion-changes" key={member.memberId}>
        <span>{agentName(member.selection.agent)}</span>
        {changes(member)}
        {canAdopt(run) && button(`adopt-${member.memberId}`, text.adopt, () => operations.adopt({ runId: run.runId, memberId: member.memberId }), { confirm: text.adoptConfirm(agentName(member.selection.agent)) })}
      </div>)}
      {adoption}
      <div className="collab-actions">
        {onOpenDiscussion && run.status !== "discarded" && <button className="collab-adopt" onClick={() => onOpenDiscussion(run.runId)} type="button">{text.openDiscussion}</button>}
        {run.status === "running" && button("stop", text.stop, () => operations.stop(run.runId))}
        {endButtons}
      </div>
      {trouble}
    </article>;
  }

  if (runKind(run) === "review" && run.reviewLoop) {
    const loop = run.reviewLoop;
    const implementer = run.members[0];
    const reviewerName = agentName(loop.reviewer.agent);
    const implementerName = implementer ? agentName(implementer.selection.agent) : "";
    const round = loop.rounds.at(-1);
    const parts = reviewRounds(run).filter((item) => item.findings !== undefined)
      .map((item) => item.findings ? text.roundFindings(item.round, item.findings) : text.roundCleared(item.round)).join(text.roundSeparator);
    const retry = !isRunActive(run) && !run.adoption && run.status !== "discarded" && (loop.outcome === "failed" || loop.outcome === "unparsed" || loop.outcome === "interrupted") && loop.rounds.length < loop.maxRounds;
    return <article className={`collab-run is-${run.status}`}>
      <header className="collab-run-head">
        <span aria-hidden="true" className="collab-glyph is-small"><Icon name="loop" size={17} /></span>
        <strong>{isRunActive(run) ? text.reviewTitle(loop.maxRounds) : text.reviewDone(loop.rounds.length)}</strong>
        <em>{isRunActive(run)
          ? `${text.reviewRound(currentReviewRound(run), loop.maxRounds)}${round && (round.status === "implementing" || round.status === "reviewing") ? ` · ${text.reviewPhase[round.status]}` : ""}`
          : loop.outcome ? text.outcome(loop.outcome, findingsLeft(run)) : text[run.status === "discarded" ? "discarded" : run.status === "failed" ? "failed" : run.status === "stopped" ? "stopped" : "interrupted"]}</em>
      </header>
      <p className="collab-task">{run.task}</p>
      {isRunActive(run) ? <>
        <div className="collab-badges">{implementer && memberBadge(implementer, text.implementer)}<span className="collab-badge is-plain">{renderAvatar?.(loop.reviewer.agent, 14)}<span>{reviewerName} · {text.diagramReview}</span></span></div>
        {run.checkCommand && <p className="collab-facts">{text.checkFact(run.checkCommand.command)}</p>}
        <div className="collab-actions">{button("stop", text.stop, () => operations.stop(run.runId))}</div>
      </> : <>
        {parts && <p className="collab-facts">{text.reviewSummary(implementerName, reviewerName, parts)}</p>}
        {loop.rounds.some((item) => item.decision?.blockingFindings.length) && <details className="collab-detail"><summary>{text.roundsDetail}</summary>
          <ol className="collab-rounds-list">{loop.rounds.map((item) => <li key={item.round}>
            <strong>{text.reviewRound(item.round, loop.maxRounds)}</strong>
            {item.check && <small className={item.check.status === "passed" ? "is-good" : "is-bad"}> · {text.checkStatus[item.check.status]}</small>}
            {item.decision && <ul>{item.decision.blockingFindings.map((finding, index) => <li key={index}><code>{finding.file}{finding.line ? `:${finding.line}` : ""}</code> {finding.reason}</li>)}</ul>}
            {item.decision?.summary && <p>{item.decision.summary}</p>}
          </li>)}</ol>
        </details>}
        {implementer && changes(implementer)}
        {adoption}
        <div className="collab-actions">
          {implementer && canAdopt(run) && changeTotals(implementer.changes).files > 0 && button("adopt", text.adoptChanges, () => operations.adopt({ runId: run.runId, memberId: implementer.memberId }), { primary: true, confirm: text.adoptConfirm(implementerName) })}
          {retry && button("retry", text.retryReview, () => operations.retryReview(run.runId), { title: text.retryReviewHint })}
          {endButtons}
        </div>
      </>}
      {trouble}
    </article>;
  }

  const { done, total } = memberProgress(run);
  const judgeName = run.judge ? agentName(run.judge.agent) : undefined;
  const ranked = run.verdict ? rankedMembers(run) : [];
  const title = isRunActive(run) ? text.competition
    : run.verdict ? (run.verdict.source === "judge" ? text.judgeRanked : text.checksRanked)
    : `${text.competition} · ${text[run.status === "discarded" ? "discarded" : run.status === "failed" ? "failed" : run.status === "stopped" ? "stopped" : run.status === "interrupted" ? "interrupted" : "failed"]}`;
  return <article className={`collab-run is-${run.status}`}>
    <header className="collab-run-head">
      <span aria-hidden="true" className="collab-glyph is-small"><Icon name="compete" size={17} /></span>
      <strong>{title}</strong>
      <em>{run.status === "judging" ? text.judging : run.status === "preparing" ? text.preparing : isRunActive(run) ? text.progress(done, total) : run.verdict?.source === "judge" && judgeName ? text.judgedBy(judgeName) : ""}</em>
    </header>
    <p className="collab-task">{run.task}</p>
    {isRunActive(run) || !run.verdict ? <>
      <div className="collab-badges">{run.members.map((member) => <span className="collab-member" key={member.memberId}>
        {memberBadge(member, memberWord(member, text))}
        {/* One member stopped alone, the others working on (the service's `run.stop` with a member). */}
        {isRunActive(run) && isMemberActive(member) && run.members.filter(isMemberActive).length > 1 && <button aria-label={text.stopMember(agentName(member.selection.agent))} className="icon-button small collab-member-stop"
          disabled={busy} onClick={() => void act(`stop-${member.memberId}`, () => operations.stop(run.runId, member.memberId))} title={text.stopMember(agentName(member.selection.agent))} type="button"><Icon name="stop" size={11} /></button>}
      </span>)}</div>
      <p className="collab-facts">{[run.checkCommand ? text.checkFact(run.checkCommand.command) : text.noCheckFact, judgeName ? text.judgeFact(judgeName, run.status === "running" || run.status === "preparing") : text.noJudgeFact].join(" · ")}</p>
      {isRunActive(run) ? <div className="collab-actions">
        {run.judge && run.status === "running" && button("judge", text.judgeNow, () => operations.judge(run.runId), { title: text.judgeNowHint })}
        {button("stop", text.stop, () => operations.stop(run.runId))}
      </div> : endActions}
    </> : <>
      {run.verdict.source === "checks" && run.judge && <p className="collab-detail-line">{text.verdictFallback}</p>}
      <ol className="collab-ranking">{ranked.map(({ member, rank, reason }, index) => {
        const isAdopted = run.adoption?.memberId === member.memberId;
        return <li className={`collab-rank${index === 0 && !run.adoption ? " is-first" : ""}${isAdopted ? " is-adopted" : ""}`} key={member.memberId}>
          <span className="collab-rank-number">{rank ?? "–"}</span>
          <div className="collab-rank-body">
            <span className="collab-rank-name">{memberBadge(member, undefined, false)}<small className={memberTone(member)}>{memberWord(member, text)}</small></span>
            {reason && <p className="collab-reason">{reason}</p>}
            {changes(member)}
          </div>
          <span className="collab-rank-action">
            {isAdopted ? <span className="collab-adopted-mark"><Icon name="check" size={13} />{text.adopted}</span>
              : canAdopt(run) && changeTotals(member.changes).files > 0 && button(`adopt-${member.memberId}`, index === 0 ? text.adoptBest : text.adopt, () => operations.adopt({ runId: run.runId, memberId: member.memberId }), { primary: index === 0, confirm: text.adoptConfirm(agentName(member.selection.agent)) })}
          </span>
        </li>;
      })}</ol>
      {adoption}
      <Gathering agentName={agentName} busy={busy} gatherers={gatherers} onGather={(gatherer) => void act("gather", () => operations.gather({ runId: run.runId, gatherer }))}
        renderAvatar={renderAvatar} run={run} text={text} />
      {endActions}
    </>}
    {trouble}
  </article>;
}

/** Each read-only Agent with each of its models, as "Agent · model". */
function gathererOptions(gatherers: readonly AgentChoice[]): { key: string; label: string; agent: AgentChoice; model: string }[] {
  return gatherers.flatMap((agent) => (agent.models ?? []).map((model) => ({ key: `${agent.id}:${model.id}`, label: `${agent.name} · ${model.name}`, agent, model: model.id })));
}

/**
 * An ended competition's versions gathered by one read-only Agent, at a press: its summary, the merge order it suggests
 * and its notes, under the ranking. Nothing is merged or adopted by it.
 */
function Gathering({ run, text, gatherers, agentName, renderAvatar, busy, onGather }: {
  run: CollaborationRun;
  text: CollaborationText;
  gatherers: readonly AgentChoice[];
  agentName: (agent: AgentKind) => string;
  renderAvatar?: RenderAvatar;
  busy: boolean;
  onGather: (gatherer: RunAgent) => void;
}) {
  const locale = useLocale();
  const options = gathererOptions(gatherers);
  // The judge's Agent and model first, where it can gather; else the first there is.
  const judged = run.judge ? `${run.judge.agent}:${run.judge.model}` : undefined;
  const [choice, setChoice] = useState(() => options.find((option) => option.key === judged)?.key ?? options[0]?.key);
  const gathering = run.gathering;
  const name = gathering ? agentName(gathering.gatherer.agent) : "";
  const memberName = (memberId: string) => {
    const member = run.members.find((candidate) => candidate.memberId === memberId);
    return member ? agentName(member.selection.agent) : memberId;
  };
  const chosen = options.find((option) => option.key === choice) ?? options[0];
  if (!gathering && !(canGather(run) && chosen)) return null;
  return <div className="collab-gathering">
    {gathering && (gatheringInFlight(run) ? <p className="collab-facts" role="status">{text.gathering(name)}</p> : <>
      <strong className="collab-gathering-title">{renderAvatar?.(gathering.gatherer.agent, 14)}{text.gatheredBy(name)}</strong>
      {gathering.summary ? <>
        <p className="collab-gathering-summary">{gathering.summary}</p>
        {gathering.proposedMerge && <>
          <div className="collab-merge-order"><span>{text.mergeOrder}</span>
            {gathering.proposedMerge.memberIds.map((memberId, index) => {
              const member = run.members.find((candidate) => candidate.memberId === memberId);
              return <span className="collab-merge-step" key={memberId}>
                {index > 0 && <span aria-hidden="true">→</span>}
                <span className="collab-badge is-plain">{member && renderAvatar?.(member.selection.agent, 14)}<span>{memberName(memberId)}</span></span>
              </span>;
            })}
          </div>
          <p className="collab-gathering-notes">{text.mergeNotes(gathering.proposedMerge.notes)} {text.oneAtATime}</p>
        </>}
      </> : gathering.detail && <p className="collab-detail-line">{text.gatherFailed(serviceMessage(locale, gathering.detail))}</p>}
    </>)}
    {canGather(run) && chosen && <div className="collab-gather-row">
      {text.gatherBefore && <span>{text.gatherBefore}</span>}
      <select aria-label={text.gatherer} disabled={busy} onChange={(event) => setChoice(event.target.value)} value={chosen.key}>
        {options.map((option) => <option key={option.key} value={option.key}>{option.label}</option>)}
      </select>
      <span>{text.gatherAfter}</span>
      <button className="collab-adopt" disabled={busy} onClick={() => onGather({ agent: chosen.agent.id, model: chosen.model,
        reasoningEffort: run.judge?.agent === chosen.agent.id && run.judge.model === chosen.model ? run.judge.reasoningEffort : null, permissionMode: null })} type="button">
        {gathering ? text.gatherAgain : text.gather}
      </button>
    </div>}
  </div>;
}

/**
 * The chip by a conversation's composer while a run it started is at work,
 * or has something left to adopt: a press opens the Collaboration tab.
 */
export function RunChip({ runs, onOpen, onOpenDiscussion, agentName = (agent) => agent }: {
  runs: readonly CollaborationRun[];
  onOpen: () => void;
  /** A discussion opens in the middle, where it is held. */
  onOpenDiscussion?: (runId: string) => void;
  agentName?: (agent: AgentKind) => string;
}) {
  const text = useCollaborationText();
  const run = runs.find(isRunActive) ?? runs[0];
  if (!run) return null;
  const kind = runKind(run) === "review" ? text.review : runKind(run) === "discussion" ? text.discussion : text.competition;
  const speaking = speakingTurn(run);
  const speaker = speaking && run.members.find((member) => member.memberId === speaking.memberId);
  const label = isRunActive(run)
    ? runKind(run) === "discussion" ? speaker ? text.chipDiscussionSpeaking(agentName(speaker.selection.agent)) : text.chipDiscussionWaiting
    : runKind(run) === "review" ? text.chipReview(currentReviewRound(run))
      : run.status === "judging" ? text.chipJudging : text.chipCompetition(memberProgress(run).done, memberProgress(run).total)
    : run.status === "interrupted" ? text.chipInterrupted(kind) : text.chipToAdopt(kind);
  const open = runKind(run) === "discussion" && onOpenDiscussion ? () => onOpenDiscussion(run.runId) : onOpen;
  return <button className={`collab-chip-status${isRunActive(run) ? " is-active" : ""}`} onClick={open} title={text.chipTitle} type="button">
    <i aria-hidden="true" /><span>{label}</span>
  </button>;
}
