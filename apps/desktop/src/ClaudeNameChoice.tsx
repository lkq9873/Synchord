import { useId, useState } from "react";
import { InfoTip } from "./InfoTip";
import type { UserSettings } from "./generated/UserSettings";
import { useUiText } from "./locale";

/** Where people report and measure the count (anthropics/claude-code#97074). */
export const CLAUDE_NAME_ISSUE = "https://github.com/anthropics/claude-code/issues/97074";

/**
 * The name Claude Code's requests go out under, asked once before the first
 * message to Claude Code (someone careful with the
 * allowance has to know before it is spent, not after). Claude Code labels
 * them `sdk-cli` in the mode Synchord runs it in, which Anthropic currently
 * counts at about twice the terminal's share of the five-hour allowance;
 * `synchord` counted as the terminal does, but Anthropic has not said whether
 * a tool may name its requests. Both answers weigh the same: neither is the
 * primary button. Not a dialog and never in the way: a message sent without
 * answering keeps Claude Code's own name, and the card stays until answered.
 */
export function ClaudeNameChoice({ settings, connected, saved, onUpdateSettings, onSaved, onDismissSaved }: {
  settings: UserSettings;
  connected: boolean;
  /** Answered here a moment ago: say where the answer can be changed. */
  saved: boolean;
  onUpdateSettings: (settings: UserSettings) => Promise<void>;
  onSaved: () => void;
  onDismissSaved: () => void;
}) {
  const copy = useUiText().claudeName;
  const [choosing, setChoosing] = useState(false);
  if (settings.claudeRequestsAsSynchord === undefined) {
    const choose = (synchord: boolean) => {
      setChoosing(true);
      void onUpdateSettings({ ...settings, claudeRequestsAsSynchord: synchord })
        .then(onSaved, () => undefined)
        .finally(() => setChoosing(false));
    };
    return <section aria-labelledby="claude-name-choice-title" className="claude-name-choice">
      <strong id="claude-name-choice-title">{copy.title}</strong>
      <p>{copy.body} <a href={CLAUDE_NAME_ISSUE} rel="noreferrer" target="_blank">{copy.issue}</a></p>
      <div className="claude-name-actions">
        <button className="button secondary compact" disabled={!connected || choosing} onClick={() => choose(true)} type="button">{copy.useSynchord}</button>
        <button className="button secondary compact" disabled={!connected || choosing} onClick={() => choose(false)} type="button">{copy.keepDefault}</button>
      </div>
    </section>;
  }
  return saved
    ? <p className="claude-name-saved" role="status">{copy.saved}<button aria-label={copy.dismiss} className="icon-button small" onClick={onDismissSaved} type="button">×</button></p>
    : null;
}

/**
 * Settings → Agent → Claude Code, what Synchord does for it: the same
 * choice, kept here for good. The risk stays on the row's face; how it was
 * measured and what is set sit behind the "?" as the other rows keep their
 * details.
 */
export function ClaudeNameRow({ settings, connected, onUpdateSettings }: {
  settings: UserSettings;
  connected: boolean;
  onUpdateSettings: (settings: UserSettings) => Promise<void>;
}) {
  const copy = useUiText().claudeName;
  const titleId = useId();
  return <li className="agent-page-row" data-kind="request_name">
    <div className="agent-page-row-text">
      <strong id={titleId}>{copy.switchLabel}</strong>
      <span className="agent-page-row-detail">{copy.help}<InfoTip>{copy.more} <a href={CLAUDE_NAME_ISSUE} rel="noreferrer" target="_blank">{copy.issue}</a></InfoTip></span>
    </div>
    <div className="agent-page-row-control">
      <input aria-labelledby={titleId} checked={settings.claudeRequestsAsSynchord === true} disabled={!connected} onChange={(event) => void onUpdateSettings({ ...settings, claudeRequestsAsSynchord: event.target.checked })} type="checkbox" />
    </div>
  </li>;
}
