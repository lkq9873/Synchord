import { useEffect, useState } from "react";

import { useUiText } from "../locale";
import { useModalBehavior } from "../modalBehavior";
import type { PhoneBootstrap } from "../phoneContract";
import type { Gateway, StoredDevice } from "./gateway";
import { LanguagePicker } from "./LanguagePicker";
import { disableNotifications, enableNotifications, pushBlock } from "./notifications";
import type { PhoneLanguage } from "./phoneLocale";

/** This phone: its name, its language, notifications, and disconnecting it. */
export function PhoneSettings({ device, gateway, bootstrap, language = "auto", onLanguage, onRefresh, onClose, onForget }: {
  device: StoredDevice;
  gateway: Gateway;
  bootstrap?: PhoneBootstrap;
  language?: PhoneLanguage;
  onLanguage?: (language: PhoneLanguage) => void;
  /** Read what the computer says of this phone again: whether it is notified, and of what went wrong. */
  onRefresh: () => void;
  onClose: () => void;
  onForget: () => void;
}) {
  const text = useUiText().phone.settings;
  const languageText = useUiText().phone.language;
  const dialogRef = useModalBehavior(true, onClose);
  // What this sheet turned on or off, until the computer's own word is read again.
  const [changed, setChanged] = useState<boolean>();
  const [working, setWorking] = useState(false);
  const [failed, setFailed] = useState<string>();
  const [confirming, setConfirming] = useState(false);
  const block = pushBlock(bootstrap);
  const subscribed = changed ?? bootstrap?.device.pushSubscribed ?? false;
  // eslint-disable-next-line react-hooks/exhaustive-deps -- once, as the sheet opens
  useEffect(() => onRefresh(), []);

  async function toggle(on: boolean) {
    if (!bootstrap || working) return;
    setWorking(true);
    setFailed(undefined);
    try {
      if (on) setChanged(await enableNotifications(gateway, bootstrap));
      else { await disableNotifications(gateway); setChanged(false); }
    } catch (cause) {
      setFailed(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setWorking(false);
      onRefresh();
    }
  }

  return (
    <div className="dialog-backdrop phone-sheet-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="phone-settings-title" aria-modal="true" className="phone-sheet" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="phone-settings-title">{text.title}</h2>
        <dl className="phone-facts">
          <dt>{text.name}</dt><dd>{device.name}</dd>
          <dt>{text.computer}</dt><dd><code>{device.serverId.slice(0, 8)}</code></dd>
        </dl>
        {onLanguage && <section className="phone-sheet-section">
          <LanguagePicker onChange={onLanguage} value={language} />
          <p className="phone-muted">{languageText.note}</p>
        </section>}
        <section className="phone-sheet-section">
          <h3>{text.notifications}</h3>
          {block === "unavailable" ? <p className="phone-muted">{text.unavailable(bootstrap?.push.reason)}</p>
            : block === "unsupported" ? <p className="phone-muted">{text.unsupported}</p>
            : block === "denied" ? <p className="phone-muted">{text.denied}</p>
            : <>
              <label className="phone-switch">
                <span>{subscribed ? text.enabled : text.enable}</span>
                <input checked={subscribed} disabled={working} onChange={(event) => void toggle(event.target.checked)} role="switch" type="checkbox" />
              </label>
              {/* The computer's last trouble sending one; giving it the subscription again resumes them. */}
              {subscribed && bootstrap?.push.lastError && <>
                <p className="phone-muted">{text.lastError(bootstrap.push.lastError)}</p>
                <button className="button secondary phone-wide" disabled={working} onClick={() => void toggle(true)} type="button">{text.again}</button>
              </>}
            </>}
          {failed && <p className="phone-error" role="alert">{failed}</p>}
        </section>
        <section className="phone-sheet-section">
          {confirming ? <>
            <p>{text.forgetHint}</p>
            <div className="phone-actions">
              <button className="button danger" onClick={onForget} type="button">{text.forget}</button>
              <button className="button ghost" onClick={() => setConfirming(false)} type="button">{text.close}</button>
            </div>
          </> : <button className="button secondary phone-wide" onClick={() => setConfirming(true)} type="button">{text.forget}</button>}
        </section>
        <button className="button primary phone-wide" onClick={onClose} type="button">{text.close}</button>
      </div>
    </div>
  );
}
