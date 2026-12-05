import { useCallback, useEffect, useState } from "react";

import { editable, matching, parseTyped, sameValue, SCOPES, shadowingSource, valueAt, winningSource } from "./claudeSettings";
import { MapSetting, ObjectSetting } from "./ClaudeSettingShapes";
import { settingDescription } from "./claudeSettingText";
import type { ClaudeSettingKey } from "./generated/ClaudeSettingKey";
import type { ClaudeSettingScope } from "./generated/ClaudeSettingScope";
import type { ClaudeSettings } from "./generated/ClaudeSettings";
import type { ClaudeSettingsWrite } from "./generated/ClaudeSettingsWrite";
import type { JsonValue } from "./generated/serde_json/JsonValue";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { rpcFailure } from "./reviewPresentation";
import { callSettings, inConversation, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

const READ: SettingsMethod = { session: "session.claudeSettings.read", agent: "agent.claudeSettings.read", withFolder: true };
const SET: SettingsMethod = { session: "session.claudeSettings.set", agent: "agent.claudeSettings.set", withFolder: true };

/**
 * Claude Code's own `/config` (`session.claudeSettings.*`): every key its
 * settings files accept, what is in effect for this folder and which file
 * says so, and one key written at a time to the file chosen -- user, project
 * or this machine's project -- as its own `/config` writes them. What a
 * write changed is said after; a file above the one written that still wins
 * is named rather than left to surprise. Credentials, hooks and permission
 * rules never come through here.
 *
 * From Claude Code's page in Settings → Agent, the same for the project
 * chosen there (`agent.claudeSettings.*`); with no project, only the
 * person's own file, which a short-lived Claude Code is not started for.
 */
export function ClaudeSettingsDialog(props: SettingsSourceProps & { initialQuery?: string; onClose: () => void }) {
  const { initialQuery = "", onClose } = props;
  const source = useSettingsSource(props);
  // No folder to resolve: the project's files are not this dialog's to write.
  const userOnly = !inConversation(source) && !source.workspacePath;
  const text = useUiText().claudeSettings;
  const locale = useLocale();
  const ref = useModalBehavior(true, onClose);
  const [settings, setSettings] = useState<ClaudeSettings>();
  const [failure, setFailure] = useState<string>();
  const [scope, setScope] = useState<ClaudeSettingScope>("user");
  const [query, setQuery] = useState(initialQuery);
  const [saving, setSaving] = useState<string>();
  const [outcome, setOutcome] = useState<{ key: string; words: string; warning: boolean }>();

  const said = (cause: unknown) => rpcFailure(cause instanceof Error ? cause.message : String(cause)).message;
  const read = useCallback(async () => {
    try {
      setSettings(await callSettings<ClaudeSettings>(source, READ));
      setFailure(undefined);
    } catch (cause) { setFailure(said(cause)); }
  }, [source]);
  useEffect(() => { void read(); }, [read]);

  // A list as its items, an object as `name: value` pairs; inside them a
  // text is quoted (one set empty shows as ""), a list is in brackets and a
  // group of fields in braces, so the sandbox's network rules read apart
  // from its other fields.
  const inner = (value: JsonValue | undefined): string => {
    if (typeof value === "string") return JSON.stringify(value);
    if (Array.isArray(value)) return `[${value.map(inner).join(", ")}]`;
    if (value && typeof value === "object") return `{${pairs(value)}}`;
    return shown(value);
  };
  const pairs = (value: { [field: string]: JsonValue | undefined }) => Object.entries(value).map(([name, each]) => `${name}: ${inner(each)}`).join(", ");
  const shown = (value: JsonValue | undefined): string => {
    if (value === undefined || value === null) return text.none;
    if (typeof value === "boolean") return value ? text.on : text.off;
    if (Array.isArray(value)) return value.length ? value.map((each) => typeof each === "string" ? each : inner(each)).join(", ") : text.none;
    if (typeof value === "object") return pairs(value) || text.none;
    return typeof value === "string" ? value : JSON.stringify(value);
  };
  const sourceName = (source: string) => text.source[source] ?? source;

  async function write(key: ClaudeSettingKey, value: JsonValue | null) {
    if (saving) return;
    setSaving(key.key);
    setOutcome(undefined);
    try {
      const written = await callSettings<ClaudeSettingsWrite>(source, SET, { key: key.key, scope, value });
      setSettings(written.settings);
      const shadow = value === null ? undefined : shadowingSource(written.settings, key.key, scope);
      setOutcome(shadow
        ? { key: key.key, words: text.shadowed(sourceName(shadow), shown(written.effective)), warning: true }
        : { key: key.key, words: text.saved(shown(written.previousEffective ?? key.defaultValue), shown(written.effective ?? key.defaultValue)), warning: false });
    } catch (cause) {
      setOutcome({ key: key.key, words: text.refused(said(cause)), warning: true });
      void read();
    } finally { setSaving(undefined); }
  }

  const keys = settings ? matching(settings.keys.filter((key) => key.scopes.includes(scope)), query, (description) => settingDescription(locale, description)) : [];
  return <div className="dialog-backdrop" role="presentation" onClick={onClose}>
    <div aria-labelledby="claude-settings-title" aria-modal="true" className="rewind-dialog claude-settings-dialog" ref={ref} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
      <header className="claude-settings-head">
        <h2 id="claude-settings-title">{text.title}</h2>
        <p className="rewind-note">{text.intro}</p>
      </header>
      <div className="claude-settings-scope" role="radiogroup" aria-label={text.writeTo}>
        <span>{text.writeTo}</span>
        {SCOPES.map((each) => <button aria-checked={scope === each} disabled={userOnly && each !== "user"} key={each} onClick={() => { setScope(each); setOutcome(undefined); }} role="radio" title={userOnly && each !== "user" ? text.userOnly : text.scopeDetail[each]} type="button">{text.scope[each]}</button>)}
      </div>
      <p className="claude-settings-file">{text.scopeDetail[scope]}</p>
      {userOnly && <p className="claude-settings-file" role="note">{text.userOnly}</p>}
      <input aria-label={text.search} className="claude-settings-search" onChange={(event) => setQuery(event.target.value)} placeholder={text.search} type="search" value={query} />
      {!settings && !failure && <p className="rewind-note">{text.loading}</p>}
      {failure && !settings && <p role="alert">{text.failed(failure)}</p>}
      {settings && keys.length === 0 && <p className="rewind-note">{text.noMatch}</p>}
      {settings && <ul className="claude-settings-list">
        {keys.map((key) => <SettingRow busy={saving === key.key} disabled={saving !== undefined && saving !== key.key} effective={settings.values[key.key]} key={key.key}
          onWrite={(value) => void write(key, value)} outcome={outcome?.key === key.key ? outcome : undefined}
          here={valueAt(settings, scope, key.key)} setting={key} shown={shown} source={winningSource(settings, key.key)} sourceName={sourceName} />)}
      </ul>}
      <div className="approval-actions">
        <button className="button ghost" onClick={onClose} type="button">{text.close}</button>
      </div>
    </div>
  </div>;
}

function SettingRow({ setting, here, effective, source, busy, disabled, outcome, shown, sourceName, onWrite }: {
  setting: ClaudeSettingKey;
  /** The value the chosen file sets, if it sets one. */
  here: JsonValue | undefined;
  effective: JsonValue | undefined;
  source: string | undefined;
  busy: boolean;
  disabled: boolean;
  outcome?: { words: string; warning: boolean };
  shown: (value: JsonValue | undefined) => string;
  sourceName: (source: string) => string;
  onWrite: (value: JsonValue | null) => void;
}) {
  const text = useUiText().claudeSettings;
  const locale = useLocale();
  const current = here ?? effective ?? setting.defaultValue;
  const [draft, setDraft] = useState(() => editable(setting, current));
  const [problem, setProblem] = useState<string>();
  // The box follows the file when the key or its value changes, and only
  // then: as an effect it also ran after the first render, and a value typed
  // before it ran was put back (the settings test failed so on a busy machine).
  const now = JSON.stringify(current ?? null);
  const [seen, setSeen] = useState({ setting, now });
  if (seen.setting !== setting || seen.now !== now) {
    setSeen({ setting, now });
    setDraft(editable(setting, current));
    setProblem(undefined);
  }
  const commit = () => {
    if (draft === editable(setting, current)) return;
    const parsed = parseTyped(setting, draft);
    if ("problem" in parsed) { setProblem(parsed.problem === "number" ? text.wholeNumber : text.choose); return; }
    setProblem(undefined);
    if (!sameValue(parsed.value, here)) onWrite(parsed.value);
  };
  const inEffect = source === undefined
    ? `${shown(effective ?? setting.defaultValue)} · ${text.defaultValue}`
    : `${shown(effective)} · ${text.from(sourceName(source))}`;
  const id = `claude-setting-${setting.key}`;
  const control = (() => {
    switch (setting.kind) {
      case "boolean":
        return <input aria-describedby={`${id}-about`} checked={current === true} disabled={busy || disabled} id={id} onChange={(event) => { if (event.target.checked !== here) onWrite(event.target.checked); }} type="checkbox" />;
      case "enum":
        return <select aria-describedby={`${id}-about`} disabled={busy || disabled} id={id} onChange={(event) => onWrite(event.target.value)} value={typeof current === "string" ? current : ""}>
          {typeof current !== "string" && <option value="">{text.none}</option>}
          {(setting.choices ?? []).map((choice) => <option key={choice} value={choice}>{choice}</option>)}
        </select>;
      // 2.1.329's attribution and skill listings: their own rows under the key.
      case "object":
      case "string_map":
        return null;
      case "string_list":
        return <textarea aria-describedby={`${id}-about`} disabled={busy || disabled} id={id} onBlur={commit} onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => { if (event.key === "Escape") { event.stopPropagation(); setDraft(editable(setting, current)); } }} placeholder={text.listHint} rows={2} value={draft} />;
      default:
        return <input aria-describedby={`${id}-about`} disabled={busy || disabled} id={id} inputMode={setting.kind === "integer" ? "numeric" : undefined} onBlur={commit} onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => { if (event.key === "Enter") commit(); if (event.key === "Escape") { event.stopPropagation(); setDraft(editable(setting, current)); } }} type="text" value={draft} />;
    }
  })();
  return <li className={`claude-setting${here === undefined ? " is-inherited" : ""}`}>
    <div className="claude-setting-top">
      <label htmlFor={id}><code>{setting.key}</code></label>
      <span className="claude-setting-control">{control}</span>
    </div>
    <p className="claude-setting-about" id={`${id}-about`}>{settingDescription(locale, setting.description)}</p>
    {setting.kind === "object" && <ObjectSetting disabled={busy || disabled} onWrite={onWrite} setting={setting} value={here} />}
    {setting.kind === "string_map" && <MapSetting disabled={busy || disabled} onWrite={onWrite} setting={setting} value={here} />}
    <p className="claude-setting-state">
      <span>{text.inEffect(inEffect)}</span>
      {here === undefined ? <em>{text.notSet}</em> : <button className="text-button" disabled={busy || disabled} onClick={() => onWrite(null)} type="button">{text.clear}</button>}
      {busy && <em>{text.saving}</em>}
    </p>
    {problem && <p className="claude-setting-problem" role="alert">{problem}</p>}
    {outcome && <p className={`claude-setting-outcome${outcome.warning ? " is-warning" : ""}`} role="status">{outcome.words}</p>}
  </li>;
}
