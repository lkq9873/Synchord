import { useCallback, useEffect, useState } from "react";

import { agentSettingText } from "./agentSettingText";
import { editable, parseTyped, sameValue } from "./claudeSettings";
import { ObjectSetting } from "./ClaudeSettingShapes";
import type { AgentSettingKey } from "./generated/AgentSettingKey";
import type { AgentSettings } from "./generated/AgentSettings";
import type { AgentSettingsWrite } from "./generated/AgentSettingsWrite";
import type { JsonValue } from "./generated/serde_json/JsonValue";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { rpcFailure } from "./reviewPresentation";
import { callAgentd } from "./rpc";

/**
 * Antigravity's own `/config` (`agent.settings.*`, its lane's of 2026-11-23):
 * the global settings its language server reads for every conversation, one
 * written at a time and read back, and its Google One AI credits. A key only
 * the agy CLI reads, or one each conversation's own approval mode overrides,
 * is shown with why, never offered to change. The conversation it is opened
 * from names the side whose Antigravity this is (`sessionId`, which the
 * desktop host routes by; the service reads only `agent`); opened from
 * Settings → Agent with none, it is the side of the project chosen there
 * (`serviceId`), or the one in front.
 */
export function AntigravitySettingsDialog({ sessionId, serviceId, agentName, onClose }: { sessionId?: string; serviceId?: string; agentName: string; onClose: () => void }) {
  const text = useUiText().agentSettings;
  const words = useUiText().claudeSettings;
  const locale = useLocale();
  const ref = useModalBehavior(true, onClose);
  const [settings, setSettings] = useState<AgentSettings>();
  const [failure, setFailure] = useState<string>();
  const [saving, setSaving] = useState<string>();
  const [outcome, setOutcome] = useState<{ key: string; words: string; warning: boolean }>();
  const said = (cause: unknown) => rpcFailure(cause instanceof Error ? cause.message : String(cause)).message;
  // The conversation names its side; without one, the chosen project's service does.
  const call = <T,>(method: string, params: Record<string, unknown>) => sessionId
    ? callAgentd<T>(method, { agent: "antigravity", sessionId, ...params })
    : serviceId ? callAgentd<T>(method, { agent: "antigravity", ...params }, serviceId) : callAgentd<T>(method, { agent: "antigravity", ...params });
  const read = useCallback(async () => {
    try {
      setSettings(await call<AgentSettings>("agent.settings.read", {}));
      setFailure(undefined);
    } catch (cause) { setFailure(said(cause)); }
    // `call` reads these two alone.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [serviceId, sessionId]);
  useEffect(() => { void read(); }, [read]);

  const shown = (value: JsonValue | undefined): string => {
    if (value === undefined || value === null) return words.none;
    if (typeof value === "boolean") return value ? words.on : words.off;
    if (Array.isArray(value)) return value.length ? value.map(String).join(", ") : words.none;
    if (typeof value === "object") return Object.entries(value).map(([name, each]) => `${name}: ${typeof each === "string" ? JSON.stringify(each) : shown(each ?? null)}`).join(", ") || words.none;
    return typeof value === "string" ? value : JSON.stringify(value);
  };

  async function write(key: AgentSettingKey, value: JsonValue | null) {
    if (saving) return;
    setSaving(key.key);
    setOutcome(undefined);
    try {
      const written = await call<AgentSettingsWrite>("agent.settings.set", { key: key.key, value });
      setSettings(written.settings);
      setOutcome(written.verified
        ? { key: key.key, words: words.saved(shown(written.previousEffective ?? key.defaultValue), shown(written.effective ?? key.defaultValue)), warning: false }
        : { key: key.key, words: text.notVerified, warning: true });
    } catch (cause) {
      setOutcome({ key: key.key, words: words.refused(said(cause)), warning: true });
      void read();
    } finally { setSaving(undefined); }
  }

  const credits = settings?.credits;
  return <div className="dialog-backdrop" role="presentation" onClick={onClose}>
    <div aria-labelledby="agent-settings-title" aria-modal="true" className="rewind-dialog claude-settings-dialog" ref={ref} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
      <header className="claude-settings-head">
        <h2 id="agent-settings-title">{text.title(agentName)}</h2>
        <p className="rewind-note">{text.intro(agentName)}</p>
      </header>
      {credits && <p className="claude-settings-file" role="status">{credits.available && typeof credits.balance === "number"
        ? text.credits(credits.balance, credits.planName ?? undefined)
        : text.noCredits(agentSettingText(locale, credits.detail ?? "") || text.noCreditsWhy)}</p>}
      {!settings && !failure && <p className="rewind-note">{words.loading}</p>}
      {failure && !settings && <p role="alert">{words.failed(failure)}</p>}
      {settings && <ul className="claude-settings-list">
        {settings.keys.map((key) => <AgentSettingRow busy={saving === key.key} disabled={saving !== undefined && saving !== key.key} key={key.key} onWrite={(value) => void write(key, value)}
          outcome={outcome?.key === key.key ? outcome : undefined} setting={key} shown={shown} value={settings.values[key.key]} />)}
      </ul>}
      <div className="approval-actions">
        <button className="button ghost" onClick={onClose} type="button">{words.close}</button>
      </div>
    </div>
  </div>;
}

function AgentSettingRow({ setting, value, busy, disabled, outcome, shown, onWrite }: {
  setting: AgentSettingKey;
  value: JsonValue | undefined;
  busy: boolean;
  disabled: boolean;
  outcome?: { words: string; warning: boolean };
  shown: (value: JsonValue | undefined) => string;
  onWrite: (value: JsonValue | null) => void;
}) {
  const text = useUiText().agentSettings;
  const words = useUiText().claudeSettings;
  const locale = useLocale();
  const current = value ?? setting.defaultValue;
  const [draft, setDraft] = useState(() => editable(setting, current));
  const [problem, setProblem] = useState<string>();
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
    if ("problem" in parsed) { setProblem(parsed.problem === "number" ? words.wholeNumber : words.choose); return; }
    setProblem(undefined);
    if (!sameValue(parsed.value, value)) onWrite(parsed.value);
  };
  const id = `agent-setting-${setting.key}`;
  const off = busy || disabled;
  const control = !setting.writable ? null : (() => {
    switch (setting.kind) {
      case "boolean":
        return <input aria-describedby={`${id}-about`} checked={current === true} disabled={off} id={id} onChange={(event) => onWrite(event.target.checked)} type="checkbox" />;
      case "enum":
        return <select aria-describedby={`${id}-about`} disabled={off} id={id} onChange={(event) => onWrite(event.target.value)} value={typeof current === "string" ? current : ""}>
          {typeof current !== "string" && <option value="">{words.none}</option>}
          {(setting.choices ?? []).map((choice) => <option key={choice} value={choice}>{choice}</option>)}
        </select>;
      case "object":
        return null;
      default:
        return <input aria-describedby={`${id}-about`} disabled={off} id={id} inputMode={setting.kind === "integer" ? "numeric" : undefined} onBlur={commit} onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => { if (event.key === "Enter") commit(); if (event.key === "Escape") { event.stopPropagation(); setDraft(editable(setting, current)); } }} type="text" value={draft} />;
    }
  })();
  return <li className={`claude-setting${value === undefined ? " is-inherited" : ""}`}>
    <div className="claude-setting-top">
      <label htmlFor={setting.writable ? id : undefined}><code>{setting.key}</code></label>
      <span className="claude-setting-control">{control ?? (!setting.writable && <em>{setting.cliOnly ? text.cliOnly : text.readOnly}</em>)}</span>
    </div>
    <p className="claude-setting-about" id={`${id}-about`}>{agentSettingText(locale, setting.description)}</p>
    {setting.writable && setting.kind === "object" && <ObjectSetting describe={(description) => agentSettingText(locale, description)} disabled={off} onWrite={onWrite} setting={setting} value={value} />}
    {setting.note && <p className="claude-setting-about">{agentSettingText(locale, setting.note)}</p>}
    <p className="claude-setting-state">
      <span>{words.inEffect(value === undefined ? `${shown(setting.defaultValue)} · ${words.defaultValue}` : shown(value))}</span>
      {setting.writable && value !== undefined && <button className="text-button" disabled={off} onClick={() => onWrite(null)} type="button">{words.clear}</button>}
      {busy && <em>{words.saving}</em>}
    </p>
    {problem && <p className="claude-setting-problem" role="alert">{problem}</p>}
    {outcome && <p className={`claude-setting-outcome${outcome.warning ? " is-warning" : ""}`} role="status">{outcome.words}</p>}
  </li>;
}
