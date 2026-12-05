import { useState, type FormEvent } from "react";

import { extensionRefusal } from "./agentdText";
import type { AgentKind } from "./generated/AgentKind";
import type { PluginOption } from "./generated/PluginOption";
import type { PluginOptions } from "./generated/PluginOptions";
import { useLocale, useUiText } from "./locale";
import { rpcFailure } from "./reviewPresentation";
import { callAgentd } from "./rpc";

/**
 * The settings a Claude Code plugin declares (its manifest's `userConfig`),
 * given to Claude Code with `agent.plugin.configure`, which keeps them where
 * it keeps them. A sensitive value is never shown: left empty, it stays as it
 * is. What is shown after saving is what agentd read back.
 */
export function PluginSettingsForm({ agent, workspacePath, sessionId, plugin, name, options: initial, busy, onClose }: {
  agent: AgentKind;
  workspacePath: string;
  sessionId?: string;
  plugin: string;
  name: string;
  options: PluginOption[];
  busy: boolean;
  onClose: () => void;
}) {
  const text = useUiText().toolsExtensions.plugins;
  const locale = useLocale();
  const [options, setOptions] = useState(initial);
  const [values, setValues] = useState<Record<string, string>>(() => Object.fromEntries(initial.map((option) => [option.key, option.sensitive ? "" : option.value ?? ""])));
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<string>();
  const [saved, setSaved] = useState(false);
  const label = (option: PluginOption) => option.title ?? option.key;

  async function save(event: FormEvent) {
    event.preventDefault();
    if (saving || busy) return;
    const changed: Record<string, string> = {};
    for (const option of options) {
      const value = (values[option.key] ?? "").trim();
      if (!value) {
        if (option.required && !option.sensitive && !option.value) { setFailure(text.enterValue.replace("{name}", label(option))); return; }
        continue;
      }
      if (option.kind === "number" && !Number.isFinite(Number(value))) { setFailure(text.enterNumber.replace("{name}", label(option))); return; }
      if (option.sensitive || value !== (option.value ?? "")) changed[option.key] = value;
    }
    if (Object.keys(changed).length === 0) { setSaved(true); return; }
    setSaving(true);
    setFailure(undefined);
    setSaved(false);
    try {
      const reply = await callAgentd<PluginOptions>("agent.plugin.configure", { agent, workspacePath, sessionId, plugin, values: changed });
      setOptions(reply.options);
      setValues(Object.fromEntries(reply.options.map((option) => [option.key, option.sensitive ? "" : option.value ?? ""])));
      setSaved(true);
    } catch (cause) {
      const { message } = rpcFailure(cause instanceof Error ? cause.message : String(cause));
      setFailure(extensionRefusal(locale, message) ?? message);
    } finally {
      setSaving(false);
    }
  }

  return <form className="plugin-settings" aria-label={text.settingsFor.replace("{name}", name)} onSubmit={(event) => void save(event)}>
    <p>{text.settingsIntro}</p>
    {options.map((option) => {
      const id = `plugin-setting-${plugin}-${option.key}`;
      const set = (value: string) => { setValues((current) => ({ ...current, [option.key]: value })); setSaved(false); setFailure(undefined); };
      return <div className="plugin-setting" key={option.key}>
        <label htmlFor={id}>{label(option)}{option.required && <small className="plugin-setting-required">{text.required}</small>}</label>
        {option.kind === "boolean"
          ? <select id={id} value={values[option.key] ?? ""} onChange={(event) => set(event.target.value)}>
            <option value="">{text.unset}</option>
            <option value="true">{text.on}</option>
            <option value="false">{text.off}</option>
          </select>
          : <input id={id} autoComplete="off" inputMode={option.kind === "number" ? "decimal" : undefined} spellCheck={false}
            type={option.sensitive ? "password" : "text"} value={values[option.key] ?? ""} onChange={(event) => set(event.target.value)} />}
        {option.description && <small>{option.description}</small>}
        {option.sensitive && <small>{text.sensitive}</small>}
        {option.default !== undefined && !option.sensitive && <small>{text.defaultValue.replace("{value}", option.default)}</small>}
      </div>;
    })}
    {failure && <p className="mcp-add-error" role="alert">{failure}</p>}
    {saved && <p role="status">{text.saved}</p>}
    <div className="extension-management-actions">
      <button className="button primary compact" type="submit" disabled={saving || busy}>{saving ? text.saving : text.saveSettings}</button>
      <button className="button ghost compact" type="button" onClick={onClose}>{text.close}</button>
    </div>
  </form>;
}
