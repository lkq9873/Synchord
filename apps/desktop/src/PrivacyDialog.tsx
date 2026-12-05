import { useCallback, useEffect, useState } from "react";

import { extensionRefusal } from "./agentdText";
import type { SessionPrivacy } from "./generated/SessionPrivacy";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { rpcFailure } from "./reviewPresentation";
import { callSettings, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

const READ: SettingsMethod = { session: "session.privacy.read", agent: "agent.privacy.read", withAgent: true };
const SET: SettingsMethod = { session: "session.privacy.set", agent: "agent.privacy.set", withAgent: true };

/**
 * Grok Build's `/privacy`: whether xAI may keep and train on the person's
 * coding data -- an xAI account setting, opted out by default, changed
 * through Grok as its own settings change it. Read fresh on opening; a change
 * xAI refused (a team's zero data retention, an admin's choice) leaves the
 * reading as it was and says why. From Grok Build's page in Settings →
 * Agent, the same (`agent.privacy.*`), through a Grok Build of its own that
 * opens no conversation.
 */
export function PrivacyDialog(props: SettingsSourceProps & { onClose: () => void }) {
  const { onClose } = props;
  const source = useSettingsSource(props);
  const text = useUiText().privacy;
  const locale = useLocale();
  const dialogRef = useModalBehavior(true, onClose);
  // What agentd explains reads in the person's language; xAI's own words stay.
  const said = (cause: unknown) => {
    const { message } = rpcFailure(cause instanceof Error ? cause.message : String(cause));
    return extensionRefusal(locale, message) ?? message;
  };
  const [privacy, setPrivacy] = useState<SessionPrivacy>();
  const [readFailure, setReadFailure] = useState<string>();
  const [writeFailure, setWriteFailure] = useState<string>();
  const [saving, setSaving] = useState(false);

  const read = useCallback(async () => {
    try {
      setPrivacy(await callSettings<SessionPrivacy>(source, READ));
      setReadFailure(undefined);
    } catch (cause) {
      setReadFailure(said(cause));
    }
  }, [source]);
  useEffect(() => { void read(); }, [read]);

  async function choose(optedIn: boolean) {
    if (saving) return;
    setSaving(true);
    setWriteFailure(undefined);
    try {
      setPrivacy(await callSettings<SessionPrivacy>(source, SET, { codingDataOptedIn: optedIn }));
    } catch (cause) {
      setWriteFailure(said(cause));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="privacy-dialog-title" aria-modal="true" className="rewind-dialog memories-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="privacy-dialog-title">{text.title}</h2>
        <p className="rewind-note">{text.intro}</p>
        {!privacy && !readFailure && <p className="rewind-note">{text.loading}</p>}
        {readFailure && !privacy && <p role="alert">{text.failed(readFailure)}</p>}
        {privacy && !privacy.signedIn && <p className="rewind-note" role="note">{text.signedOut}</p>}
        {privacy?.signedIn && <div className="memories-switches">
          <label className="memories-switch">
            <input checked={privacy.codingDataOptedIn} disabled={saving} onChange={(event) => void choose(event.target.checked)} type="checkbox" />
            <span>
              <strong>{text.optIn}{saving && <em className="memories-saving">{text.saving}</em>}</strong>
              <small>{text.detail}</small>
              <small>{text.account}</small>
            </span>
          </label>
        </div>}
        {writeFailure && <p role="alert">{text.refused(writeFailure)}</p>}
        <div className="rewind-actions">
          <button className="button primary" onClick={onClose} type="button">{text.close}</button>
        </div>
      </div>
    </div>
  );
}
