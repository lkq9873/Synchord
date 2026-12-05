import { Fragment, useEffect, useRef, useState, type ReactNode } from "react";

import { Icon } from "./Icon";
import { canSpeak, speakingTurn } from "./collaborationRuns";
import { useCollaborationText } from "./collaborationText";
import type { AgentKind } from "./generated/AgentKind";
import type { CollaborationRun } from "./generated/CollaborationRun";
import type { RunDiscussionTurn } from "./generated/RunDiscussionTurn";
import type { SpeakDiscussionParams } from "./generated/SpeakDiscussionParams";
import { useLocale } from "./locale";
import { rpcFailure } from "./reviewPresentation";
import { serviceMessage } from "./serviceText";
import type { RenderAvatar } from "./SessionTeamPanel";

/** The first line of a task, short enough for a title. */
function headline(task: string): string {
  const line = task.trim().split("\n")[0] ?? "";
  return line.length > 80 ? `${line.slice(0, 79)}…` : line;
}

function working(turn: RunDiscussionTurn, activeRequestId: string | null | undefined): boolean {
  return turn.requestId === activeRequestId || turn.status === "preparing" || turn.status === "running" || turn.status === "checking";
}

/**
 * A discussion, held in the middle like a conversation of several: the task as the person's first words, then
 * each contribution in turn -- the line the person added, if any, and the
 * member's reply under its name. Below, who speaks next is the person's
 * choice, with a line of their own if they like (`run.speak`). Nobody speaks
 * unasked, and no reply or mention picks the next speaker.
 */
export function DiscussionView({ run, connected, agentName, renderAvatar, renderReply, onOpenConversation, onClose, operations }: {
  run: CollaborationRun;
  connected: boolean;
  agentName: (agent: AgentKind) => string;
  renderAvatar?: RenderAvatar;
  /** A reply's words as a conversation shows an Agent's; plain text where none is given. */
  renderReply?: (text: string) => ReactNode;
  onOpenConversation: (sessionId: string) => void;
  onClose: () => void;
  operations: {
    speak: (params: SpeakDiscussionParams) => Promise<unknown>;
    stop: (runId: string, memberId?: string) => Promise<unknown>;
    resume: (runId: string) => Promise<unknown>;
  };
}) {
  const text = useCollaborationText();
  const locale = useLocale();
  const [line, setLine] = useState("");
  const [chosen, setChosen] = useState<string>();
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<string>();
  // A press the service may have taken though its answer was lost is sent again
  // under the same identity, so it is never taken twice (`run.speak` is idempotent).
  const unanswered = useRef<{ requestId: string; memberId: string; message: string | null } | undefined>(undefined);
  const scroll = useRef<HTMLDivElement>(null);
  const turns = run.discussion?.turns ?? [];
  const activeRequestId = run.discussion?.activeRequestId;
  const speaking = speakingTurn(run);
  const memberOf = (memberId: string) => run.members.find((member) => member.memberId === memberId);
  const nameOf = (memberId: string) => {
    const member = memberOf(memberId);
    return member ? agentName(member.selection.agent) : memberId;
  };
  // Offered first: the member who has spoken least lately, then the order they were chosen in.
  const lastSpoke = (memberId: string) => turns.reduce((at, turn) => turn.memberId === memberId ? turn.number : at, 0);
  const suggested = [...run.members].sort((a, b) => lastSpoke(a.memberId) - lastSpoke(b.memberId))[0]?.memberId;
  const speaker = chosen && memberOf(chosen) ? chosen : suggested;
  const open = canSpeak(run) && connected;
  const last = turns.at(-1);

  // The newest words in view, as a conversation keeps them.
  useEffect(() => {
    const box = scroll.current;
    if (box) box.scrollTop = box.scrollHeight;
  }, [turns.length, last?.reply, last?.status]);

  async function act(operation: () => Promise<unknown>, after?: () => void) {
    setPending(true);
    setFailure(undefined);
    try {
      await operation();
      after?.();
    } catch (cause) {
      setFailure(text.operationFailed(serviceMessage(locale, rpcFailure(cause instanceof Error ? cause.message : String(cause)).message)));
    } finally {
      setPending(false);
    }
  }

  function speak() {
    if (!speaker || !open || pending) return;
    const message = line.trim() || null;
    const kept = unanswered.current;
    const request = kept && kept.memberId === speaker && kept.message === message ? kept : { requestId: crypto.randomUUID(), memberId: speaker, message };
    unanswered.current = request;
    void act(() => operations.speak({ runId: run.runId, ...request }), () => {
      unanswered.current = undefined;
      setLine("");
    });
  }

  const ended = run.status === "stopped" ? text.stopped : run.status === "interrupted" ? text.interrupted
    : run.status === "failed" ? text.failed : run.status === "discarded" ? text.discarded : undefined;
  return <section aria-label={text.discussion} className="discussion-view">
    <header className="discussion-head">
      <span aria-hidden="true" className="collab-glyph is-small"><Icon name="discussion" size={17} /></span>
      <strong title={run.task}>{text.discussionTitle(headline(run.task))}</strong>
      <span className="discussion-members">{run.members.map((member) => {
        const name = agentName(member.selection.agent);
        return <button aria-label={text.openConversation(name)} disabled={!member.sessionId} key={member.memberId}
          onClick={() => member.sessionId && onOpenConversation(member.sessionId)} title={text.openConversation(name)} type="button">
          {renderAvatar?.(member.selection.agent, 22) ?? name}
        </button>;
      })}</span>
      <button aria-label={text.backToConversation} className="icon-button small" onClick={onClose} title={text.backToConversation} type="button"><Icon name="close" size={15} /></button>
    </header>
    <div className="discussion-scroll" ref={scroll}>
      <ol className="discussion-turns">
        <li className="discussion-person"><p>{run.task}</p></li>
        {turns.map((turn) => {
          const member = memberOf(turn.memberId);
          const name = nameOf(turn.memberId);
          return <Fragment key={turn.requestId}>
            {turn.message && <li className="discussion-person"><p>{turn.message}</p></li>}
            <li className="discussion-member">
              <span className="discussion-name">{member && renderAvatar?.(member.selection.agent, 18)}<strong>{name}</strong></span>
              {turn.reply ? <div className="discussion-reply">{renderReply ? renderReply(turn.reply) : <p>{turn.reply}</p>}</div>
                : working(turn, activeRequestId) ? <p className="discussion-thinking" role="status">{text.thinking}</p>
                : <p className="collab-detail-line">{turn.detail ? serviceMessage(locale, turn.detail) : text.memberStatus[turn.status]}</p>}
              {turn.replyTruncated && member?.sessionId && <button className="text-button" onClick={() => onOpenConversation(member.sessionId!)} type="button">{text.replyCut}</button>}
            </li>
          </Fragment>;
        })}
      </ol>
    </div>
    <footer className="discussion-composer">
      {run.status === "running" ? <div className="discussion-box">
        <textarea aria-label={text.addLine} disabled={!connected || pending || Boolean(speaking)} onChange={(event) => setLine(event.target.value)}
          onKeyDown={(event) => {
            // Enter speaks, as the composer sends; Shift+Enter is a new line, and an input method's Enter is its own.
            if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
              event.preventDefault();
              speak();
            }
          }} placeholder={text.addLine} rows={2} value={line} />
        <div className="discussion-send">
          <span className="discussion-to">{text.sendTo}</span>
          <span aria-label={text.sendTo} className="collab-chips" role="radiogroup">{run.members.map((member) => {
            const on = member.memberId === speaker;
            return <button aria-checked={on} className={`collab-chip${on ? " is-on" : ""}`} disabled={!open || pending} key={member.memberId}
              onClick={() => setChosen(member.memberId)} role="radio" type="button">
              {renderAvatar?.(member.selection.agent, 16)}{agentName(member.selection.agent)}
            </button>;
          })}</span>
          {speaking ? <button className="collab-ghost" disabled={pending || !connected} onClick={() => void act(() => operations.stop(run.runId, speaking.memberId))} type="button">{text.stop}</button>
            : <button className="collab-go" disabled={!open || pending || !speaker} onClick={speak} type="button">{text.speak}</button>}
        </div>
      </div> : <div className="discussion-ended">
        <span>{ended}</span>
        {(run.status === "stopped" || run.status === "interrupted") && <button className="collab-go" disabled={pending || !connected}
          onClick={() => void act(() => operations.resume(run.runId))} title={text.resumeDiscussionHint} type="button">{text.resume}</button>}
      </div>}
      {failure && <p className="collab-problem" role="alert">{failure}</p>}
    </footer>
  </section>;
}
