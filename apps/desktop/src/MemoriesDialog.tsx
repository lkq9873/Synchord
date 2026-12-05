import { useCallback, useEffect, useState } from "react";

import type { ResetSessionMemoriesResponse } from "./generated/ResetSessionMemoriesResponse";
import type { SessionMemoriesResponse } from "./generated/SessionMemoriesResponse";
import type { SessionMemorySettings } from "./generated/SessionMemorySettings";
import type { UpdateSessionMemoriesResponse } from "./generated/UpdateSessionMemoriesResponse";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callSettings, inConversation, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

type Switch = "useMemories" | "generateMemories";
const READ: SettingsMethod = { session: "session.memories.read", agent: "agent.memories.read", withAgent: true, withFolder: true };
const ENABLE: SettingsMethod = { session: "session.memories.enable", agent: "agent.memories.enable", withAgent: true, withFolder: true };
const UPDATE: SettingsMethod = { session: "session.memories.update", agent: "agent.memories.update", withAgent: true, withFolder: true };
const RESET: SettingsMethod = { session: "session.memories.reset", agent: "agent.memories.reset", withAgent: true };

/**
 * Codex's `/memories` (C7): its two memory switches, which are defaults every
 * Codex conversation shares, and a reset of everything Codex remembers.
 *
 * Read fresh on opening and after every change -- another client can change
 * Codex's configuration, and Synchord keeps no copy. A change Codex saved but
 * could not read back, or saved without confirming it for this conversation,
 * is said so with the step to retry; the requested values are never shown in
 * place of a reading, and a saved change is never quietly undone.
 *
 * From Codex's page in Settings → Agent, the same defaults for the project
 * chosen there (`agent.memories.*`): no conversation is open, so a change
 * reaches the conversations started after it.
 */
export function MemoriesDialog(props: SettingsSourceProps & { onClose: () => void }) {
  const { onClose } = props;
  const source = useSettingsSource(props);
  const here = inConversation(source);
  const text = useUiText().memories;
  const dialogRef = useModalBehavior(true, onClose);
  const [settings, setSettings] = useState<SessionMemorySettings>();
  const [reading, setReading] = useState(true);
  const [readFailure, setReadFailure] = useState<string>();
  const [writeFailure, setWriteFailure] = useState<string>();
  const [busy, setBusy] = useState<Switch | "enable" | "reset">();
  const [warnings, setWarnings] = useState<string[]>([]);
  // Saved, then not read back: the switches' state is not known.
  const [unread, setUnread] = useState(false);
  // Generation saved as the default but not confirmed for this conversation:
  // the value to send again.
  const [unapplied, setUnapplied] = useState<boolean>();
  const [confirmingReset, setConfirmingReset] = useState(false);
  const [resetDone, setResetDone] = useState(false);

  const read = useCallback(async () => {
    setReading(true);
    try {
      const reply = await callSettings<SessionMemoriesResponse>(source, READ);
      setSettings(reply.settings);
      setUnread(false);
      setReadFailure(undefined);
    } catch (cause) {
      setReadFailure(String(cause));
    } finally {
      setReading(false);
    }
  }, [source]);
  useEffect(() => { void read(); }, [read]);

  function settle(reply: UpdateSessionMemoriesResponse) {
    setWarnings(reply.warnings);
    setSettings(reply.settings);
    setUnread(!reply.settings);
  }

  async function write(step: Switch | "enable", value?: boolean) {
    if (busy) return;
    setBusy(step);
    setWriteFailure(undefined);
    setResetDone(false);
    try {
      if (step === "enable") {
        settle(await callSettings<UpdateSessionMemoriesResponse>(source, ENABLE));
      } else {
        // Only the switch that changed: the other is the user's to keep.
        const reply = await callSettings<UpdateSessionMemoriesResponse>(source, UPDATE, { [step]: value });
        settle(reply);
        if (step === "generateMemories") setUnapplied(reply.currentThreadGenerationApplied === false ? value : undefined);
      }
    } catch (cause) {
      // Codex refused the write, so nothing changed.
      setWriteFailure(String(cause));
    } finally {
      setBusy(undefined);
    }
  }

  async function reset() {
    if (busy) return;
    setBusy("reset");
    setWriteFailure(undefined);
    try {
      await callSettings<ResetSessionMemoriesResponse>(source, RESET, { confirm: true });
      setConfirmingReset(false);
      setResetDone(true);
      setWarnings([]);
      await read();
    } catch (cause) {
      setWriteFailure(String(cause));
    } finally {
      setBusy(undefined);
    }
  }

  const switchRow = (name: Switch, label: string, hint: string) => (
    <label className="memories-switch">
      <input checked={Boolean(settings?.[name])} disabled={Boolean(busy)} onChange={(event) => void write(name, event.target.checked)} type="checkbox" />
      <span><strong>{label}{busy === name && <em className="memories-saving">{text.saving}</em>}</strong><small>{hint}</small></span>
    </label>
  );

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="memories-dialog-title" aria-modal="true" className="rewind-dialog memories-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="memories-dialog-title">{confirmingReset ? text.resetTitle : text.title}</h2>
        {confirmingReset ? <>
          <p>{text.resetBody}</p>
          {writeFailure && <p role="alert">{writeFailure}</p>}
          <div className="rewind-actions">
            <button className="button ghost" disabled={Boolean(busy)} onClick={() => setConfirmingReset(false)} type="button">{text.cancel}</button>
            <button className="button danger" disabled={Boolean(busy)} onClick={() => void reset()} type="button">{busy === "reset" ? text.saving : text.resetConfirm}</button>
          </div>
        </> : <>
          <p className="rewind-note">{text.intro}</p>
          {reading && !settings && !readFailure && <p className="rewind-note">{text.loading}</p>}
          {readFailure && !settings && <p role="alert">{text.failed(readFailure)}</p>}
          {settings && !settings.enabled && <div className="memories-off">
            <p>{text.off}</p>
            <button className="button secondary" disabled={Boolean(busy)} onClick={() => void write("enable")} type="button">{busy === "enable" ? text.saving : text.enable}</button>
            {here && <small>{text.enableHint}</small>}
          </div>}
          {settings?.enabled && <div className="memories-switches">
            {switchRow("useMemories", text.use, text.useHint)}
            {switchRow("generateMemories", text.generate, here ? text.generateHint : text.generateHintAll)}
          </div>}
          {unread && <p className="memories-notice" role="status">{text.unread} <button className="text-button" disabled={reading} onClick={() => void read()} type="button">{text.readAgain}</button></p>}
          {unapplied !== undefined && <p className="memories-notice" role="status">{text.notApplied} <button className="text-button" disabled={Boolean(busy)} onClick={() => void write("generateMemories", unapplied)} type="button">{text.retry}</button></p>}
          {warnings.length > 0 && <ul className="memories-warnings">{warnings.map((warning) => <li key={warning}>{warning}</li>)}</ul>}
          {resetDone && <p className="memories-notice" role="status">{text.resetDone}</p>}
          {writeFailure && <p role="alert">{writeFailure}</p>}
          <div className="rewind-actions memories-actions">
            {(settings || unread) && <button className="button ghost memories-reset" disabled={Boolean(busy)} onClick={() => { setConfirmingReset(true); setWriteFailure(undefined); }} type="button">{text.reset}</button>}
            <button className="button primary" onClick={onClose} type="button">{text.close}</button>
          </div>
        </>}
      </div>
    </div>
  );
}
