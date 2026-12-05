import { useEffect, useState, type ReactNode } from "react";

import synchordMark from "./assets/synchord-mark.svg";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { ComposerInput } from "./ComposerInput";
import { greeting } from "./userProfile";

/** Why a conversation cannot start yet, and what fixes it. */
export interface StartBlocker {
  message: string;
  action?: { label: string; run: () => void };
}

/** Presentation only: App owns the draft, launch configuration and native session. */
export function NewConversation({
  agentPicker, workspacePicker, placePicker, startTags, configuration, modePicker, teamPicker, notice, error,
  connected, connecting, busy, busyLabel, canCreate, blocker, nudge = 0,
  onConnect, onCreate, prompt, onPromptChange, userName = "",
}: {
  agentPicker: ReactNode;
  /** Under the greeting: its question. */
  workspacePicker: ReactNode;
  /**
   * Above the composer, after the Agent: the folder, its branch and whether
   * a worktree is made. They were among the
   * controls under it, which grew longer than a conversation's; those are
   * the conversation's own now.
   */
  placePicker?: ReactNode;
  /** The start choices changed from their defaults, under the box: a tag each, its × back to the default (StartSettings.tsx). */
  startTags?: ReactNode;
  configuration: ReactNode;
  modePicker?: ReactNode;
  /** Leading a team, for the Agents whose conversations can. */
  teamPicker?: ReactNode;
  notice?: ReactNode;
  error?: ReactNode;
  connected: boolean;
  connecting: boolean;
  busy: boolean;
  /** What is under way while busy, where it is more than starting the Agent. */
  busyLabel?: string;
  canCreate: boolean;
  /**
   * What is missing, said under the composer instead of a silently disabled
   * Send (nothing happened, with no word why).
   */
  blocker?: StartBlocker;
  /** Counts attempts to start while blocked; each one draws the eye again. */
  nudge?: number;
  onConnect: () => void;
  onCreate: (prompt: string) => void;
  prompt: string;
  onPromptChange: (prompt: string) => void;
  /** Who the greeting is for; empty greets without a name. */
  userName?: string;
}) {
  const text = useUiText();
  // The greeting follows the part of the day, like Claude's app.
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), 60_000);
    return () => window.clearInterval(timer);
  }, []);

  return <section className="new-conversation" aria-label={text.workbench.newSession}>
    <div className="new-conversation-content">
      {/* Synchord's mark above the greeting, in one colour and faint, as
          Antigravity's and Codex's start pages have theirs. Only a picture: nothing reads or clicks it. */}
      <img alt="" aria-hidden="true" className="new-conversation-mark" draggable={false} src={synchordMark} />
      <h1>{greeting(now, userName, text.profile.greetings)}</h1>
      <div className="new-conversation-project">{workspacePicker}</div>
      {/* The same composer as a conversation's: a flat box that grows with
          the draft, and under it what a conversation has there too -- how it
          may act and whether it leads a team on the left, its model and
          effort on the right. Which Agent and where
          are chosen above the box. */}
      <div className="composer new-conversation-composer">
        {connected && <div className="new-conversation-place-row">{agentPicker}{placePicker}</div>}
        <div className="composer-box">
          <div className="composer-entry">
            <ComposerInput
              aria-label={text.workspaceHome.placeholder}
              autoFocus
              disabled={busy}
              onChange={(event) => onPromptChange(event.target.value)}
              placeholder={text.workspaceHome.placeholder}
              value={prompt}
            />
            <div className="composer-actions">
              {/* Enabled with a draft even while something is missing: pressing it
                  says what, rather than doing nothing. */}
              {connected ? <button aria-label={text.workbench.sendPrompt} className="send-button" disabled={!prompt.trim() || busy} onClick={() => onCreate(prompt)} title={text.workbench.sendPrompt} type="button"><Icon name={busy ? "more" : "send"} size={18} /></button>
                : <button className="button primary compact" disabled={connecting} onClick={onConnect} type="button">{connecting ? text.connection.connecting : text.workspaceHome.connect}</button>}
            </div>
          </div>
        </div>
        {connected && <div className="composer-footer">
          <div className="composer-leading-actions new-conversation-controls">{modePicker}{teamPicker}</div>
          <div className="composer-trailing-actions">{configuration}</div>
        </div>}
        {connected && startTags}
      </div>
      <div className="new-conversation-caption">
        {connected && blocker && !busy
          // Remounted on each nudge, so its animation plays again.
          ? <p className="new-conversation-blocker" data-nudged={nudge > 0 || undefined} key={nudge} role="status">
            <Icon name="warning" size={14} /><span>{blocker.message}</span>
            {blocker.action && <button className="text-button" onClick={blocker.action.run} type="button">{blocker.action.label}</button>}
          </p>
          : busy ? <span>{busyLabel ?? text.workbench.starting}</span> : !connected && <span>{text.workspaceHome.setup}</span>}
        {/* Quiet words with their icon, not a bold line on its own. */}
        {connected && <button className="new-conversation-blank" disabled={busy || (!canCreate && !blocker)} onClick={() => onCreate("")} type="button"><Icon name="compose" size={14} />{text.workspaceHome.openEmpty}</button>}
      </div>
      {notice}
      {error}
    </div>
  </section>;
}
