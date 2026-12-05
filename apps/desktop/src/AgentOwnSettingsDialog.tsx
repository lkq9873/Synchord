import { useCallback, useEffect, useState } from "react";

import type { MuseSettingKey } from "./generated/MuseSettingKey";
import type { JsonValue } from "./generated/serde_json/JsonValue";
import { serviceMessage } from "./serviceText";

import { extensionRefusal } from "./agentdText";
import type { SessionAgentSettings } from "./generated/SessionAgentSettings";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { rpcFailure } from "./reviewPresentation";
import { callSettings, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

const READ: SettingsMethod = { session: "session.agentSettings.read", agent: "agent.museSettings.read" };
const SET_KEY: SettingsMethod = { session: "session.agentSettings.setKey", agent: "agent.museSettings.setKey" };
const SET_CONTRIBUTOR: SettingsMethod = { session: "session.agentSettings.set", agent: "agent.museSettings.set" };

/**
 * Muse Code's `/settings`, for the one setting Synchord offers: contributor
 * mode. Muse 1.4.6 hides each model's Contributor variant and
 * runs it instead while this is on; it is Muse's own setting, so its
 * terminal follows it, and so does a conversation started on Muse's default
 * model. One started on a chosen model is held to that kind from Muse 1.4.8, and says so. Read fresh on opening; a change Muse refused
 * leaves the reading as it was and says why. From Muse Code's page in
 * Settings → Agent, the same settings (`agent.museSettings.*`), with no
 * conversation to say how it was started.
 */
export function AgentOwnSettingsDialog(props: SettingsSourceProps & {
  agentName: string;
  onClose: () => void;
  /** What Muse holds, after each reading and each change. */
  onRead?: (settings: SessionAgentSettings) => void;
}) {
  const { agentName, onClose, onRead } = props;
  const source = useSettingsSource(props);
  const text = useUiText().agentOwnSettings;
  const locale = useLocale();
  const dialogRef = useModalBehavior(true, onClose);
  const said = (cause: unknown) => {
    const { message } = rpcFailure(cause instanceof Error ? cause.message : String(cause));
    return extensionRefusal(locale, message) ?? message;
  };
  const [settings, setSettings] = useState<SessionAgentSettings>();
  const [readFailure, setReadFailure] = useState<string>();
  const [writeFailure, setWriteFailure] = useState<string>();
  const [saving, setSaving] = useState(false);

  const read = useCallback(async () => {
    try {
      const reading = await callSettings<SessionAgentSettings>(source, READ);
      setSettings(reading);
      setReadFailure(undefined);
      onRead?.(reading);
    } catch (cause) {
      setReadFailure(said(cause));
    }
  }, [source]);
  useEffect(() => { void read(); }, [read]);

  /** One of Muse's other settings by its own name; `null` gives it back to Muse's default. */
  async function writeKey(key: string, value: JsonValue | null) {
    if (saving) return;
    setSaving(true);
    setWriteFailure(undefined);
    try {
      const written = await callSettings<SessionAgentSettings>(source, SET_KEY, { key, value });
      setSettings(written);
      onRead?.(written);
    } catch (cause) {
      setWriteFailure(said(cause));
    } finally {
      setSaving(false);
    }
  }

  async function choose(contributorMode: boolean) {
    if (saving) return;
    setSaving(true);
    setWriteFailure(undefined);
    try {
      const written = await callSettings<SessionAgentSettings>(source, SET_CONTRIBUTOR, { contributorMode });
      setSettings(written);
      onRead?.(written);
    } catch (cause) {
      setWriteFailure(said(cause));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="agent-own-settings-title" aria-modal="true" className="rewind-dialog memories-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="agent-own-settings-title">{text.title(agentName)}</h2>
        <p className="rewind-note">{text.intro(agentName)}</p>
        {!settings && !readFailure && <p className="rewind-note">{text.loading}</p>}
        {readFailure && !settings && <p role="alert">{text.failed(readFailure)}</p>}
        {settings && settings.contributorMode === undefined && <p className="rewind-note" role="note">{text.absent}</p>}
        {settings?.contributorMode !== undefined && <div className="memories-switches">
          <label className="memories-switch">
            <input checked={settings.contributorMode} disabled={saving} onChange={(event) => void choose(event.target.checked)} type="checkbox" />
            <span>
              <strong>{text.contributor}{saving && <em className="memories-saving">{text.saving}</em>}</strong>
              <small>{text.contributorDetail}</small>
              <small>{text.scope}</small>
            </span>
          </label>
        </div>}
        {settings?.conversationContributorMode !== undefined && <p className="rewind-note" role="note">{text.held(settings.conversationContributorMode)}</p>}
        {/* The rest of Muse's settings schema, as Muse names each (its round of 2026-11-23). */}
        {settings?.keys && settings.keys.some((setting) => setting.key !== "contributor_mode_enabled") && <section aria-label={text.others} className="muse-settings">
          <h3>{text.others}</h3>
          {settings.keys.filter((setting) => setting.key !== "contributor_mode_enabled").map((setting) => (
            <MuseSettingRow key={setting.key} onWrite={(value) => void writeKey(setting.key, value)} saving={saving} setting={setting} value={settings.values?.[setting.key]} />
          ))}
        </section>}
        {writeFailure && <p role="alert">{text.refused(writeFailure)}</p>}
        <div className="rewind-actions">
          <button className="button primary" onClick={onClose} type="button">{text.close}</button>
        </div>
      </div>
    </div>
  );
}

/**
 * One key of Muse's settings schema: a switch as on, off or Muse's default; a
 * choice among the values Muse lists; free text saved as written. A key Muse
 * does not take through its settings service is shown, not offered, with
 * Muse's reason.
 */
function MuseSettingRow({ setting, value, saving, onWrite }: {
  setting: MuseSettingKey;
  value: JsonValue | undefined;
  saving: boolean;
  onWrite: (value: JsonValue | null) => void;
}) {
  const text = useUiText().agentOwnSettings;
  const locale = useLocale();
  const written = typeof value === "string" ? value : "";
  const [draft, setDraft] = useState(written);
  useEffect(() => setDraft(written), [written]);
  const id = `muse-setting-${setting.key.replace(/[^a-z0-9]/gi, "-")}`;
  const disabled = saving || !setting.writable;
  const name = text.keyNames[setting.key] ?? setting.key;
  let control;
  if (setting.kind === "boolean") {
    control = <select disabled={disabled} id={id} onChange={(event) => onWrite(event.target.value === "" ? null : event.target.value === "on")}
      value={value === true ? "on" : value === false ? "off" : ""}>
      <option value="">{text.museDefault}</option>
      <option value="on">{text.on}</option>
      <option value="off">{text.off}</option>
    </select>;
  } else if (setting.choices && setting.choices.length > 0) {
    control = <select disabled={disabled} id={id} onChange={(event) => onWrite(event.target.value === "" ? null : event.target.value)} value={written}>
      <option value="">{text.museDefault}</option>
      {setting.choices.map((choice) => <option key={choice} value={choice}>{choice}</option>)}
    </select>;
  } else {
    control = <span className="muse-setting-text">
      <input disabled={disabled} id={id} onChange={(event) => setDraft(event.target.value)} placeholder={text.museDefault} value={draft} />
      {setting.writable && <button aria-label={`${text.save}: ${name}`} className="button ghost compact" disabled={disabled || draft === written} onClick={() => onWrite(draft === "" ? null : draft)} type="button">{text.save}</button>}
    </span>;
  }
  return <div className="muse-setting-row">
    <label htmlFor={id}><strong>{name}</strong><code>{setting.key}</code></label>
    {control}
    {!setting.writable && setting.note && <small>{serviceMessage(locale, setting.note)}</small>}
  </div>;
}
