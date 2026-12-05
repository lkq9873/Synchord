import { SentWords } from "./SessionSkills";
import { MessageAttachments } from "./ToolImages";
import { MessageReferences } from "./MessageReferences";
import { isValidElement, memo, useContext, useMemo, useRef, useState, type ReactNode } from "react";
import { TranscriptViewContext } from "./transcriptViews";

import { AgentErrorNotice } from "./AgentErrorNotice";
import { AgentWorkingMark } from "./AgentWorkingMark";
import { TeamBlocksContext, TurnIdContext, type TeamBlocks } from "./HydraBlock";
import { Icon, type IconName } from "./Icon";
import { isShellPrompt } from "./composerCommands";
import type { TurnOrigin } from "./generated/TurnOrigin";
import { useScheduledTaskName } from "./scheduledTasks";
import { useUiText } from "./locale";
import { firstUnforkableTurn } from "./forkLimits";
import type { RenderedTurn } from "./sessionHydration";
import { TeamReportsDigest } from "./SessionTeamPanel";
import { splitTeamNote } from "./teamPresentation";
import { ReviewRequestEvidence, ReviewReturnedNote } from "./ReviewPanel";
import { splitReviewRequest } from "./reviewPresentation";
import { TurnRetryNotice } from "./TurnRetryNotice";
import { TurnState, type TurnStatus } from "./TurnState";
import { TurnTimeline } from "./TurnTimeline";
import { TurnChanges } from "./TurnChanges";
import { TurnDuration } from "./TurnDuration";
import { answerStart, isCompactTurn, splitAtSteered, turnFolds } from "./turnWork";
import type { WorkspaceReference } from "./workspaceReferences";

/**
 * The conversation: each turn's prompt, anything steered into it, and the
 * Agent's timeline with its status, notices and copy action.
 *
 * Moved out of `App.tsx`, which renders it with the session state it owns and
 * keeps none of this presentation logic. `onOpenReference` must stay the stable
 * callback App creates: it reaches every memoised `RichMessage` below, and an
 * inline wrapper here would re-parse the whole conversation on every chunk.
 *
 * Each turn is drawn by a memoised `TurnView`, and `projectRenderedTurns`
 * returns an unchanged turn as the same object, so a streamed chunk redraws
 * only its own turn. The other callbacks App passes are new on every render;
 * they reach the turns through stable wrappers that call the latest ones.
 */

/**
 * What began a turn the person did not send, by that thing's own icon: the
 * background's, a team's, a review's, collaboration's. The bolt is fast
 * mode's alone (when one icon stood for both).
 */
function originIcon(origin: TurnOrigin): IconName {
  switch (origin.type) {
    case "schedule": return "schedule";
    case "background_task": return "hourglass";
    case "goal": return "target";
    case "team": return "team";
    case "review": return "review";
    case "run": return "nodes";
    case "agent": return "agent";
  }
}
export function ConversationTranscript({
  activeTurnId,
  agent,
  agentAccent,
  agentName,
  allowanceResets,
  avatar,
  copiedMessage,
  onCheckHealth,
  onCopy,
  onFork,
  onOpenInsights,
  onRewind,
  onOpenReference,
  onReply,
  turns,
  sessionId,
  workspacePath,
  taskControls,
  teamBlocks,
  historical = false,
  unfolded = false,
}: {
  activeTurnId?: string;
  /** How the session's Agent is named in this window. */
  agentName?: string;
  /** Resets of its allowance the Agent's account holds, as last read: said
   *  where a turn ended on a spent allowance. */
  allowanceResets?: number;
  /** The Agent's avatar, drawn beside its replies. */
  avatar: ReactNode;
  /** Which Agent it is: its own mark moves under a turn it is working on,
   *  in its avatar's colour -- `agentAccent` where the person chose one. */
  agent?: string;
  agentAccent?: string;
  copiedMessage?: string;
  onCheckHealth: () => void;
  onCopy: (key: string, content: string) => void;
  /** Offered only for a conversation that can branch, while it is idle. */
  onFork?: (turnId: string) => void;
  /** Claude Code's: its `/insights` reply names a file the host opens in the person's browser. */
  onOpenInsights?: () => void;
  /** Go back to before a message of the user's; offered only for an Agent
   *  that keeps file checkpoints, while it is idle. */
  onRewind?: (turnId: string) => void;
  onOpenReference: (reference: WorkspaceReference) => void;
  /** Send the person's reply, from a row of the latest ended turn that asks for one (a plan to approve). Keep it stable: turns are memoized. */
  onReply?: (text: string) => void;
  turns: RenderedTurn[];
  sessionId?: string;
  workspacePath: string;
  taskControls?: import("./SessionTasksStrip").TaskControls;
  /** The members a lead's replies started from their hydra blocks. */
  teamBlocks?: TeamBlocks;
  /** Imported item-only transcripts do not imply an unreported turn status. */
  historical?: boolean;
  /** Every finished turn's work shown, folded or not (while finding in the conversation). */
  unfolded?: boolean;
}) {
  // Verbose shows every step: a finished turn's work is not folded away either.
  const verbose = useContext(TranscriptViewContext) === "verbose";
  const latest = useRef({ onCheckHealth, onCopy, onFork, onOpenInsights, onRewind });
  latest.current = { onCheckHealth, onCopy, onFork, onOpenInsights, onRewind };
  const actions = useMemo<TurnActions>(() => ({
    checkHealth: () => latest.current.onCheckHealth(),
    copy: (key, content) => latest.current.onCopy(key, content),
    fork: (turnId) => latest.current.onFork?.(turnId),
    insights: () => latest.current.onOpenInsights?.(),
    rewind: (turnId) => latest.current.onRewind?.(turnId),
  }), []);
  // Antigravity forks no turn from its first subagent on: said on the button.
  const unforkableFrom = firstUnforkableTurn(agent, turns);
  const view = (conversationTurn: RenderedTurn, index: number) => (
    <TurnView
      actions={actions}
      // Only the turn at work draws it.
      agent={activeTurnId === conversationTurn.turnId ? agent : undefined}
      agentAccent={activeTurnId === conversationTurn.turnId ? agentAccent : undefined}
      agentName={agentName}
      // Only a turn that ended on a spent allowance says it.
      allowanceResets={conversationTurn.actionableError?.kind === "quota" ? allowanceResets : undefined}
      avatar={avatar}
      // A rewound turn is no longer the Agent's to branch or rewind from.
      canFork={Boolean(onFork) && !conversationTurn.rewound}
      canOpenInsights={Boolean(onOpenInsights)}
      forkRefused={unforkableFrom === undefined || index < unforkableFrom ? undefined : unforkableFrom > 0 ? "after" : "ever"}
      // Muse Code runs a `!` command beside its messages, and goes back to before a message alone.
      canRewind={Boolean(onRewind) && !conversationTurn.rewound && !(agent === "muse" && isShellPrompt(conversationTurn.prompt))}
      // Only the turn whose message was copied shows it.
      copiedMessage={copiedMessage?.includes(conversationTurn.turnId) ? copiedMessage : undefined}
      conversationTurn={conversationTurn}
      historical={historical}
      index={index}
      isActive={activeTurnId === conversationTurn.turnId}
      key={conversationTurn.turnId}
      onOpenReference={onOpenReference}
      // A reply from a row is for the latest turn once it has ended.
      onReply={!historical && !activeTurnId && index === turns.length - 1 ? onReply : undefined}
      sessionId={sessionId}
      taskControls={taskControls}
      unfolded={unfolded || verbose}
      workspacePath={workspacePath}
    />
  );
  // Rewound turns, run by run, folded where they were.
  const runs: { rewound: boolean; turns: [RenderedTurn, number][] }[] = [];
  turns.forEach((conversationTurn, index) => {
    const rewound = Boolean(conversationTurn.rewound);
    const last = runs.at(-1);
    if (last && last.rewound === rewound) last.turns.push([conversationTurn, index]);
    else runs.push({ rewound, turns: [[conversationTurn, index]] });
  });
  return <TeamBlocksContext.Provider value={teamBlocks}>{runs.map((run) => run.rewound
    ? <RewoundTurns count={run.turns.length} key={`rewound:${run.turns[0][0].turnId}`}>{run.turns.map(([conversationTurn, index]) => view(conversationTurn, index))}</RewoundTurns>
    : run.turns.map(([conversationTurn, index]) => view(conversationTurn, index)))}</TeamBlocksContext.Provider>;
}

/** Turns a rewind took out of the Agent's conversation, kept in the record. */
function RewoundTurns({ count, children }: { count: number; children: ReactNode }) {
  const text = useUiText().rewind;
  return (
    <details className="rewound-turns">
      <summary><Icon name="rewind" size={13} /><span>{text.rewoundTurns(count)}</span></summary>
      <div className="rewound-turns-body">{children}</div>
    </details>
  );
}

interface TurnActions {
  checkHealth: () => void;
  copy: (key: string, content: string) => void;
  fork: (turnId: string) => void;
  insights: () => void;
  rewind: (turnId: string) => void;
}

interface TurnViewProps {
  actions: TurnActions;
  agentName?: string;
  allowanceResets?: number;
  avatar: ReactNode;
  agent?: string;
  agentAccent?: string;
  canFork: boolean;
  /** Its Agent cannot fork from here: after its first subagent ("after"), or a conversation whose first turn ran one ("ever"). */
  forkRefused?: "after" | "ever";
  canOpenInsights: boolean;
  canRewind: boolean;
  copiedMessage?: string;
  conversationTurn: RenderedTurn;
  historical: boolean;
  index: number;
  isActive: boolean;
  onOpenReference: (reference: WorkspaceReference) => void;
  onReply?: (text: string) => void;
  sessionId?: string;
  taskControls?: import("./SessionTasksStrip").TaskControls;
  unfolded: boolean;
  workspacePath: string;
}


export { answerStart, splitAtSteered } from "./turnWork";

/** The same element drawn again: its type and props unchanged. App makes the
 *  avatar anew on every render, with the same props. */

function sameElement(left: ReactNode, right: ReactNode): boolean {
  if (left === right) return true;
  if (!isValidElement(left) || !isValidElement(right) || left.type !== right.type || left.key !== right.key) return false;
  const a = left.props as Record<string, unknown>;
  const b = right.props as Record<string, unknown>;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every((key) => Object.is(a[key], b[key]));
}

const TurnView = memo(function TurnView({
  actions, agent, agentAccent, agentName, allowanceResets, avatar, canFork, forkRefused, canOpenInsights, canRewind, copiedMessage, conversationTurn, historical, index, isActive,
  onOpenReference, onReply, sessionId, taskControls, unfolded, workspacePath,
}: TurnViewProps) {
  const uiText = useUiText();
  const onCheckHealth = actions.checkHealth;
  const onFork = canFork ? actions.fork : undefined;
  const onRewind = canRewind ? actions.rewind : undefined;
  const copyAction = (key: string, content: string) => (
    <button aria-label={uiText.workbench.copyMessage} onClick={() => actions.copy(key, content)} title={uiText.workbench.copyMessage} type="button"><Icon name="copy" size={14} />{copiedMessage === key && <span>{uiText.workbench.copied}</span>}</button>
  );
  const copyButton = (key: string, content: string) => <div className="message-actions">{copyAction(key, content)}</div>;
  const stateClass = isActive ? "running" : conversationTurn.terminalStatus ?? (historical ? undefined : "waiting");
  // Known statuses come from the resource layer; an unrecognised one keeps
  // the native value rather than inventing a translation for a state we do
  // not model.
  const turnStatus: TurnStatus | undefined =
    stateClass === "running" || stateClass === "waiting" || stateClass === "completed"
    || stateClass === "failed" || stateClass === "cancelled" ? stateClass : undefined;
  // Stopped by Synchord's service going away, not by the person.
  const interrupted = turnStatus === "cancelled" && conversationTurn.interrupted;
  const stateLabel = interrupted ? uiText.turnStatus.interrupted : turnStatus ? uiText.turnStatus[turnStatus] : stateClass;
  const parts = splitAtSteered(conversationTurn.segments);
  // Once a turn has ended on its answer, its work before the answer folds
  // under its duration line at the top, which opens it again (as Codex's desktop has it): the answer, what the turn changed
  // and any error stay, and so do the person's words sent into it. A turn at
  // work, or one that failed or was stopped, stays open.
  const answerFrom = answerStart(parts.last);
  const foldable = !isActive && turnFolds(conversationTurn.terminalStatus, parts, answerFrom);
  const [opened, setOpened] = useState(false);
  const folded = foldable && !opened && !unfolded;
  const fold = foldable ? { open: !folded, onToggle: () => setOpened(folded) } : undefined;
  // With work before what the person sent in, the line leads the turn in a part of its own.
  const leadingFold = fold && parts.before.length > 0;
  const agentMark = conversationTurn.commandOutput ? <div className="message-avatar agent-avatar"><Icon name="slash" size={17} /></div> : avatar;
  const agentTitle = conversationTurn.commandOutput ? "Synchord" : agentName ?? "Agent";
  const lastSegment = conversationTurn.segments.at(-1);
  const ranTools = Boolean(conversationTurn.diff?.text) || conversationTurn.segments.some((segment) => segment.type === "tool");
  // A compaction is a turn of its own on every Agent -- its own /compact, an
  // RPC on Codex and Muse -- said as one while it runs and when it ends, so it
  // reads neither as words awaiting an answer (the person stopped Grok's twice
  // for that, each before it had finished) nor, ending with no
  // text, as a turn that produced nothing. Codex says its end in a notice.
  const compacting = isCompactTurn(conversationTurn);
  const compactSaid = conversationTurn.segments.some((segment) => segment.type === "notice" && segment.text === "Context compacted");
  // A running tool shows its own progress, and streaming text is progress;
  // the dots are for the gaps between steps.
  const showWorking = isActive && !conversationTurn.retry && lastSegment?.type !== "text"
    && !(lastSegment?.type === "tool" && (lastSegment.tool.status === "in_progress" || lastSegment.tool.status === "pending"));
  // A lead's team note rides on the user's message, and a review
  // request's evidence on its brief; show their words.
  const said = splitTeamNote(conversationTurn.prompt);
  const request = splitReviewRequest(said.words);
  return (
    <div className="turn-group" data-turn-id={conversationTurn.turnId} data-turn-index={index} key={conversationTurn.turnId}>
      {conversationTurn.origin ? (
        // The Agent began this turn itself; there is no prompt of the user's
        // to show, only what prompted it.
        <div className="turn-origin-note" role="note">
          <Icon name={originIcon(conversationTurn.origin)} size={13} />
          <span>{conversationTurn.origin.type === "background_task" ? uiText.workbench.backgroundTurn
            : conversationTurn.origin.type === "goal" ? uiText.workbench.goalTurn
              : conversationTurn.origin.type === "team" ? uiText.workbench.teamTurn(conversationTurn.origin.heads.length)
                : conversationTurn.origin.type === "review" ? <ReviewReturnedNote origin={conversationTurn.origin} />
                  : conversationTurn.origin.type === "schedule" ? <ScheduledTurnName taskId={conversationTurn.origin.task_id} /> : uiText.workbench.agentTurn}</span>
          {/* A scheduled run's prompt is the task's, not the person's words in this turn. */}
          {conversationTurn.origin.type === "schedule" && conversationTurn.prompt && <small>{conversationTurn.prompt}</small>}
          {conversationTurn.origin.type === "background_task" && conversationTurn.origin.summary && <small>{conversationTurn.origin.summary}</small>}
          {conversationTurn.origin.type === "goal" && conversationTurn.origin.objective && <small>{conversationTurn.origin.objective}</small>}
          {/* What Synchord handed the lead: its heads' reports. */}
          {conversationTurn.origin.type === "team" && conversationTurn.prompt && <TeamReportsDigest prompt={conversationTurn.prompt} />}
          {/* What Synchord gave the implementer: a review's findings. */}
          {conversationTurn.origin.type === "review" && conversationTurn.prompt && <ReviewRequestEvidence evidence={conversationTurn.prompt} returned />}
        </div>
      ) : (
        <article className="message user-message">
          <div className="message-body">
            <div className="message-meta"><strong>{uiText.workbench.you}</strong>
              {/* Sent alone on another model (`/model <model> <message>`). */}
              {conversationTurn.modelForTurn && <span className="message-model" title={uiText.oneTurnModel.badge(conversationTurn.modelForTurnName ?? conversationTurn.modelForTurn)}>{conversationTurn.modelForTurnName ?? conversationTurn.modelForTurn}</span>}
              <span>{uiText.workbench.turn(index + 1)}</span></div>
            {/* What Synchord told a lead rides on this message: a mark beside
                it, not a line under it, with the note itself on hover. */}
            {said.note && <span aria-label={uiText.team.noteSent} className="message-team-mark" role="img" title={`${uiText.team.noteSent}\n\n${said.note}`}><Icon name="team" size={12} /></span>}
            <SentWords skill={conversationTurn.skill} words={request.brief} />
            {request.evidence && <ReviewRequestEvidence evidence={request.evidence} />}
            <MessageAttachments attachments={conversationTurn.attachments} sessionId={sessionId} />
            <MessageReferences mentions={conversationTurn.mentions} />
            <div className="message-actions">
              {copyAction(`user:${conversationTurn.turnId}`, [conversationTurn.skill ? `/${conversationTurn.skill.name}` : "", request.brief].filter(Boolean).join(" "))}
              {onRewind && !isActive && conversationTurn.terminalStatus && !conversationTurn.commandOutput && !conversationTurn.synchordShell
                && <button aria-label={uiText.rewind.title} onClick={() => onRewind(conversationTurn.turnId)} title={uiText.rewind.title} type="button"><Icon name="rewind" size={14} /></button>}
            </div>
          </div>
        </article>
      )}
      {leadingFold && (folded || parts.before[0].type === "steered") && (
        <article className="message agent-message agent-message-part">
          <div className="message-body">
            <div className="message-meta">{agentMark}<strong>{agentTitle}</strong></div>
            <TurnDuration active={false} fold={fold} timing={conversationTurn.timing} />
          </div>
        </article>
      )}
      {/* What was sent into the turn sits where it landed: the Agent's work
          so far above it, what the Agent did next under it. Folded, only
          the person's words show. */}
      {parts.before.filter((part) => !folded || part.type === "steered").map((part, partIndex) => part.type === "steered" ? (
        <article className="message user-message steered-message" key={part.key}>
          <div className="message-body">
            <div className="message-meta"><strong>{uiText.workbench.you}</strong><span className="steered-badge">{uiText.workbench.steeredInto}</span></div>
            <SentWords skill={part.skill} words={part.prompt} />
            {part.attachments && <MessageAttachments attachments={part.attachments} sessionId={sessionId} />}
            <MessageReferences mentions={part.mentions} />
            {copyButton(part.key, [part.skill ? `/${part.skill.name}` : "", part.prompt].filter(Boolean).join(" "))}
          </div>
        </article>
      ) : (
        <article className="message agent-message agent-message-part" key={part.key}>
          <div className="message-body">
            <div className="message-meta">{agentMark}<strong>{agentTitle}</strong></div>
            {leadingFold && partIndex === 0 && <TurnDuration active={false} fold={fold} timing={conversationTurn.timing} />}
            <TurnIdContext.Provider value={conversationTurn.turnId}>
              <TurnTimeline feedbackTurnId={conversationTurn.terminalStatus ? conversationTurn.turnId : undefined} sessionId={sessionId} onOpenReference={onOpenReference} segments={part.segments} workspacePath={workspacePath} taskControls={taskControls} />
            </TurnIdContext.Provider>
          </div>
        </article>
      ))}
      {(conversationTurn.segments.length > 0 || isActive || conversationTurn.terminalStatus) && (
        <article className="message agent-message">
          <div className="message-body">
            <div className="message-meta">{agentMark}<strong>{agentTitle}</strong>{turnStatus ? <TurnState label={stateLabel!} status={turnStatus} title={interrupted ? uiText.turnInterrupted : undefined} /> : stateClass ? <span className={`turn-state ${stateClass}`}>{stateLabel}</span> : null}</div>
            {!leadingFold && <TurnDuration active={isActive} fold={fold} timing={conversationTurn.timing} />}
            <TurnIdContext.Provider value={conversationTurn.turnId}>
              <TurnTimeline feedbackTurnId={conversationTurn.terminalStatus ? conversationTurn.turnId : undefined} running={isActive} sessionId={sessionId} onOpenReference={onOpenReference} onReply={onReply} segments={folded ? parts.last.slice(answerFrom) : parts.last} workspacePath={workspacePath} taskControls={taskControls} />
            </TurnIdContext.Provider>
            {conversationTurn.actionableError && conversationTurn.errorMessage && <AgentErrorNotice afterReply={Boolean(conversationTurn.assistantText.trim())} allowanceResets={allowanceResets} error={conversationTurn.actionableError} message={conversationTurn.errorMessage} onCheckHealth={onCheckHealth} />}
            {isActive && conversationTurn.retry && <TurnRetryNotice retry={conversationTurn.retry} />}
            {showWorking && <AgentWorkingMark accent={agentAccent} agent={conversationTurn.commandOutput ? undefined : agent} />}
            {isActive && compacting && <p className="assistant-copy empty-response compact-note">{uiText.workbench.compacting}</p>}
            {!isActive && !conversationTurn.assistantText && !ranTools && (compacting
              ? !compactSaid && <p className="assistant-copy empty-response compact-note">{conversationTurn.terminalStatus === "completed" ? uiText.workbench.compacted : uiText.workbench.compactNotDone}</p>
              : <p className={`assistant-copy empty-response${conversationTurn.producedNothing ? " produced-nothing" : ""}`}>{conversationTurn.producedNothing ? uiText.workbench.producedNothing : uiText.workbench.noText}</p>)}
            {(conversationTurn.assistantText || (onFork && !isActive && conversationTurn.terminalStatus)) && <div className="message-actions">
              {conversationTurn.assistantText && copyAction(`agent:${conversationTurn.turnId}`, conversationTurn.assistantText)}
              {onFork && !isActive && conversationTurn.terminalStatus && <button aria-disabled={forkRefused ? true : undefined} aria-label={uiText.fork.fromHere}
                className={forkRefused ? "fork-refused" : undefined} onClick={() => onFork(conversationTurn.turnId)}
                title={forkRefused === "after" ? uiText.fork.afterSubagent : forkRefused === "ever" ? uiText.fork.subagentEver : uiText.fork.fromHereHint} type="button"><Icon name="branchOut" size={14} /></button>}
            </div>}
            {/* The report an /insights turn wrote: its reply names a file nothing
                in Synchord can follow (file: links are refused), so a button opens it. */}
            {canOpenInsights && !isActive && conversationTurn.terminalStatus === "completed" && /^\/insights(?:\s|$)/.test(conversationTurn.prompt.trim())
              && <div className="insights-report"><button className="button secondary compact" onClick={actions.insights} title={uiText.workbench.openInsightsHint} type="button"><Icon name="chart" size={14} />{uiText.workbench.openInsights}</button></div>}
            {/* What the turn changed, once it has ended: while it works the
                summary only grew, in the way of the work. */}
            {!isActive && conversationTurn.diff && <TurnChanges diff={conversationTurn.diff} workspacePath={workspacePath} onOpenReference={onOpenReference} />}
          </div>
        </article>
      )}
    </div>
  );
}, (before, after) => {
  const { avatar: beforeAvatar, ...beforeRest } = before;
  const { avatar: afterAvatar, ...afterRest } = after;
  return sameElement(beforeAvatar, afterAvatar)
    && (Object.keys(beforeRest) as (keyof typeof beforeRest)[]).every((key) => Object.is(beforeRest[key], afterRest[key]));
});

/** The task a scheduled turn came from, by its name once it is read. */
function ScheduledTurnName({ taskId }: { taskId: string }) {
  const text = useUiText().scheduled;
  return <>{text.turn(useScheduledTaskName(taskId))}</>;
}
