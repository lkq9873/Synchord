import { useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent, type ReactNode } from "react";

import { ConversationTranscript } from "./ConversationTranscript";
import { sideServiceText } from "./agentdText";
import { useLocale, useUiText } from "./locale";
import { conversationTurnsFromEvents, projectRenderedTurns } from "./sessionHydration";
import type { SideView } from "./useSideConversations";
import type { WorkspaceReference } from "./workspaceReferences";

/**
 * A side conversation in the tools panel -- Codex's `/side`, `/btw` elsewhere --
 * with its own transcript and question box beside the conversation it asks
 * about, which keeps going. Whether it is kept is what the service says of it
 * (`retention`): a saved one is put away by
 * Close, listed in this tab to be opened again, and deleted only by Delete; a
 * temporary one -- or one from a service that does not say -- is discarded by
 * End, and the reason it is not kept is shown.
 */
export function SideConversationPanel({ view, agent, agentAccent, agentName, avatar, workspacePath, copiedMessage, onCopy, onOpenReference, onAsk, onStop, onEnd, onDelete }: {
  view: SideView;
  agent?: string;
  agentAccent?: string;
  agentName: string;
  avatar: ReactNode;
  workspacePath: string;
  copiedMessage?: string;
  onCopy: (key: string, content: string) => void;
  onOpenReference: (reference: WorkspaceReference) => void;
  onAsk: (prompt: string) => Promise<boolean>;
  onStop: () => void;
  /** Close: a saved side is put away, a temporary one discarded. */
  onEnd: () => void;
  /** Deletes a saved side for good; resolves false when the service kept it. */
  onDelete: () => Promise<boolean>;
}) {
  const text = useUiText().side;
  const locale = useLocale();
  const saved = view.retention?.type === "saved";
  const [draft, setDraft] = useState("");
  const [confirming, setConfirming] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [sending, setSending] = useState(false);
  const turns = useMemo(() => projectRenderedTurns(conversationTurnsFromEvents(view.events), view.events), [view.events]);
  const scroller = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);

  // Follow the answer as it streams, unless the reader scrolled up to read.
  useEffect(() => {
    const element = scroller.current;
    if (element && pinned.current) element.scrollTop = element.scrollHeight;
  }, [view.events]);

  async function submit(event?: FormEvent) {
    event?.preventDefault();
    const prompt = draft.trim();
    if (!prompt || sending || view.runningTurnId || view.ended) return;
    setSending(true);
    pinned.current = true;
    if (await onAsk(prompt)) setDraft("");
    setSending(false);
  }

  function onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
    event.preventDefault();
    void submit();
  }

  return (
    <section aria-label={text.tab} className="side-conversation">
      <header className="side-conversation-note">
        <div>
          <p>{saved ? text.explainerSaved : text.explainer}</p>
          {view.retention?.type === "temporary" && <p className="side-conversation-why">{text.temporaryWhy(sideServiceText(locale, view.retention.reason))}</p>}
        </div>
        {confirming
          ? <div className="side-conversation-actions" role="group" aria-label={text.deleteConfirm}>
              <span>{text.deleteConfirm}</span>
              <button className="button danger" disabled={deleting} onClick={() => {
                setDeleting(true);
                void onDelete().then((deleted) => { if (!deleted) { setDeleting(false); setConfirming(false); } });
              }} type="button">{deleting ? text.deleting : text.delete}</button>
              <button className="button ghost" disabled={deleting} onClick={() => setConfirming(false)} type="button">{text.keep}</button>
            </div>
          : <div className="side-conversation-actions">
              {saved && <button className="button ghost" onClick={() => setConfirming(true)} type="button">{text.delete}</button>}
              <button className="button ghost" onClick={onEnd} type="button">{saved ? text.close : text.end}</button>
            </div>}
      </header>
      <div className="side-conversation-transcript" onScroll={(event) => {
        const element = event.currentTarget;
        pinned.current = element.scrollHeight - element.scrollTop - element.clientHeight < 40;
      }} ref={scroller}>
        {view.eventsOmitted && <p className="side-conversation-status">{text.omitted}</p>}
        {turns.length === 0
          ? <p className="side-conversation-empty">{text.empty}</p>
          : <ConversationTranscript activeTurnId={view.runningTurnId} agent={agent} agentAccent={agentAccent} agentName={agentName} avatar={avatar} copiedMessage={copiedMessage}
              onCheckHealth={() => undefined} onCopy={onCopy} onOpenReference={onOpenReference} sessionId={view.sideSessionId} turns={turns} workspacePath={workspacePath} />}
      </div>
      {view.ended
        ? <p className="side-conversation-status" role="status">{view.ended === "lost" ? text.lost : text.exited}</p>
        : <form className="side-conversation-composer" onSubmit={(event) => void submit(event)}>
            <textarea aria-label={text.ask} disabled={sending} onChange={(event) => setDraft(event.target.value)} onKeyDown={onKeyDown} placeholder={text.placeholder} rows={2} value={draft} />
            {view.runningTurnId
              ? <button className="button secondary" onClick={onStop} type="button">{text.stop}</button>
              : <button className="button primary" disabled={!draft.trim() || sending} type="submit">{text.send}</button>}
          </form>}
    </section>
  );
}
