import { useCallback, useEffect, useState } from "react";

import { agentSettingText } from "./agentSettingText";
import { editable, matching, parseTyped, sameValue } from "./claudeSettings";
import type { GrokSettingKey } from "./generated/GrokSettingKey";
import type { GrokSettingScope } from "./generated/GrokSettingScope";
import type { GrokSettings } from "./generated/GrokSettings";
import type { GrokSettingsWrite } from "./generated/GrokSettingsWrite";
import type { JsonValue } from "./generated/serde_json/JsonValue";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { serviceMessage } from "./serviceText";
import { callSettings, inConversation, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

const SCOPES: readonly GrokSettingScope[] = ["user", "project"];
const READ: SettingsMethod = { session: "session.grokSettings.read", agent: "agent.grokSettings.read", withFolder: true };
const SET: SettingsMethod = { session: "session.grokSettings.set", agent: "agent.grokSettings.set", withFolder: true };

/** Where a key is drawn: other Agents' files first, as they decide what Grok Build reads at all. */
type Section = "compat" | "session" | "features" | "other";
const SECTIONS: readonly Section[] = ["compat", "session", "features", "other"];
function sectionOf(key: string): Section {
  if (key.startsWith("compat.")) return "compat";
  if (key.startsWith("session.") || key.startsWith("workflows.")) return "session";
  if (key.startsWith("features.")) return "features";
  return "other";
}

/** One file's own value for a key, if it sets one. */
function fileValue(settings: GrokSettings, scope: string, key: string): JsonValue | undefined {
  const source = settings.sources.find((each) => each.scope === scope);
  return source && Object.hasOwn(source.values, key) ? source.values[key] : undefined;
}

/**
 * The file Grok Build applies that the value in effect comes from, if one
 * does: a value the key does not take leaves the default in effect, and is
 * not said to be the file's.
 */
function appliedSource(settings: GrokSettings, key: string): string | undefined {
  return settings.sources.find((source) => source.applied && Object.hasOwn(source.values, key) && sameValue(source.values[key], settings.values[key]))?.scope;
}

/**
 * Grok Build's own `/settings` (`session.grokSettings.*`): its config.toml,
 * the user file and this folder's, each key with what is in effect and which
 * file says so, written one at a time and read back. Which file Grok Build
 * applies is the service's (`applied`, `projectApplies`): 1.0.89 reads the
 * user file when its process starts and only keeps this folder's, so a value
 * written there is said not to hold, and a change is said to take effect at
 * Grok Build's next start, not in the conversation already running. Whether
 * it reads Claude Code's, Codex's and Cursor's own files (`compat.*`) comes
 * first. From Grok Build's page in Settings → Agent, the same for the project
 * chosen there (`agent.grokSettings.*`), or the user file alone without one.
 */
export function GrokSettingsDialog(props: SettingsSourceProps & { onClose: () => void }) {
  const { onClose } = props;
  const where = useSettingsSource(props);
  // No folder: this folder's file is not there to write.
  const userOnly = !inConversation(where) && !where.workspacePath;
  const text = useUiText().grokSettings;
  const words = useUiText().claudeSettings;
  const locale = useLocale();
  const ref = useModalBehavior(true, onClose);
  const [settings, setSettings] = useState<GrokSettings>();
  const [failure, setFailure] = useState<string>();
  const [scope, setScope] = useState<GrokSettingScope>("user");
  const [query, setQuery] = useState("");
  const [saving, setSaving] = useState<string>();
  const [outcome, setOutcome] = useState<{ key: string; words: string; warning: boolean }>();
  const said = (cause: unknown) => serviceMessage(locale, cause instanceof Error ? cause.message : String(cause));
  const describe = (english: string) => agentSettingText(locale, english);

  const read = useCallback(async () => {
    try {
      setSettings(await callSettings<GrokSettings>(where, READ));
      setFailure(undefined);
    } catch (cause) { setFailure(said(cause)); }
    // `said` reads the locale only.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [where]);
  useEffect(() => { void read(); }, [read]);

  const shown = (value: JsonValue | undefined): string => {
    if (value === undefined || value === null) return words.none;
    if (typeof value === "boolean") return value ? words.on : words.off;
    return typeof value === "string" ? value : JSON.stringify(value);
  };
  const appliedHere = (each: GrokSettingScope) => settings?.sources.find((source) => source.scope === each)?.applied ?? each === "user";

  async function write(key: GrokSettingKey, value: JsonValue | null) {
    if (saving) return;
    setSaving(key.key);
    setOutcome(undefined);
    try {
      const written = await callSettings<GrokSettingsWrite>(where, SET, { key: key.key, scope, value });
      setSettings(written.settings);
      const held = appliedHere(scope) || key.projectApplies;
      setOutcome(held
        ? { key: key.key, words: text.saved(shown(written.previousEffective ?? key.defaultValue), shown(written.effective ?? key.defaultValue)), warning: false }
        : { key: key.key, words: text.keptOnly(shown(written.effective ?? key.defaultValue)), warning: true });
    } catch (cause) {
      setOutcome({ key: key.key, words: words.refused(said(cause)), warning: true });
      void read();
    } finally { setSaving(undefined); }
  }

  const source = settings?.sources.find((each) => each.scope === scope);
  const keys = settings ? matching(settings.keys.filter((key) => key.scopes.includes(scope)), query, describe) : [];
  // Said once when every key takes effect alike (1.0.89: all of them at the process's start), else on its row.
  const shared = settings?.keys.length && settings.keys.every((key) => key.takesEffect === settings.keys[0].takesEffect) ? settings.keys[0].takesEffect : undefined;
  return <div className="dialog-backdrop" role="presentation" onClick={onClose}>
    <div aria-labelledby="grok-settings-title" aria-modal="true" className="rewind-dialog claude-settings-dialog" ref={ref} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
      <header className="claude-settings-head">
        <h2 id="grok-settings-title">{text.title}</h2>
        <p className="rewind-note">{text.intro}</p>
      </header>
      <div className="claude-settings-scope" role="radiogroup" aria-label={words.writeTo}>
        <span>{words.writeTo}</span>
        {SCOPES.map((each) => <button aria-checked={scope === each} disabled={userOnly && each !== "user"} key={each} onClick={() => { setScope(each); setOutcome(undefined); }} role="radio" title={userOnly && each !== "user" ? text.userOnly : undefined} type="button">{text.scope[each]}</button>)}
      </div>
      {userOnly && <p className="claude-settings-file" role="note">{text.userOnly}</p>}
      {source && <p className="claude-settings-file">{`${source.path} · ${text.where[scope]}`}</p>}
      {settings && !appliedHere(scope) && <p className="claude-settings-file" role="note">{text.notApplied}</p>}
      {shared && <p className="rewind-note">{describe(shared)}</p>}
      {settings?.note && <details className="grok-settings-measured">
        <summary>{text.measured}</summary>
        <p>{describe(settings.note)}</p>
      </details>}
      <input aria-label={words.search} className="claude-settings-search" onChange={(event) => setQuery(event.target.value)} placeholder={words.search} type="search" value={query} />
      {!settings && !failure && <p className="rewind-note">{words.loading}</p>}
      {failure && !settings && <p role="alert">{words.failed(failure)}</p>}
      {settings && keys.length === 0 && <p className="rewind-note">{words.noMatch}</p>}
      {settings && SECTIONS.map((section) => {
        const listed = keys.filter((key) => sectionOf(key.key) === section);
        if (listed.length === 0) return null;
        return <section aria-labelledby={`grok-settings-${section}`} className="claude-settings-section" key={section}>
          <h3 id={`grok-settings-${section}`}>{text.sections[section]}</h3>
          {section === "compat" && <p className="claude-setting-about">{text.compatIntro}</p>}
          <ul className="claude-settings-list">
            {listed.map((key) => {
              const from = appliedSource(settings, key.key);
              const project = fileValue(settings, "project", key.key);
              return <GrokSettingRow busy={saving === key.key} disabled={saving !== undefined && saving !== key.key} effective={settings.values[key.key]}
                from={from === undefined ? undefined : text.file[from] ?? from} here={fileValue(settings, scope, key.key)} ignored={!key.projectApplies && project !== undefined ? shown(project) : undefined}
                key={key.key} onWrite={(value) => void write(key, value)} outcome={outcome?.key === key.key ? outcome : undefined} setting={key} shown={shown}
                takesEffect={shared === undefined ? describe(key.takesEffect) : undefined} />;
            })}
          </ul>
        </section>;
      })}
      <div className="approval-actions">
        <button className="button ghost" onClick={onClose} type="button">{words.close}</button>
      </div>
    </div>
  </div>;
}

function GrokSettingRow({ setting, here, effective, from, ignored, takesEffect, busy, disabled, outcome, shown, onWrite }: {
  setting: GrokSettingKey;
  /** The value the chosen file sets, if it sets one. */
  here: JsonValue | undefined;
  /** What Grok Build applies: the user file's value, or the key's default. */
  effective: JsonValue | undefined;
  /** The applied file that sets it, by name; none when the default holds. */
  from: string | undefined;
  /** This folder's value, which Grok Build keeps but does not apply. */
  ignored: string | undefined;
  /** When it takes effect, where it is not the same for every key. */
  takesEffect: string | undefined;
  busy: boolean;
  disabled: boolean;
  outcome?: { words: string; warning: boolean };
  shown: (value: JsonValue | undefined) => string;
  onWrite: (value: JsonValue | null) => void;
}) {
  const text = useUiText().grokSettings;
  const words = useUiText().claudeSettings;
  const locale = useLocale();
  const current = here ?? effective ?? setting.defaultValue;
  const [draft, setDraft] = useState(() => editable(setting, current));
  const [problem, setProblem] = useState<string>();
  // The box follows the file when the key or its value changes, and only then
  // (as Claude Code's settings window does, so a value being typed is kept).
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
    // The service takes a whole number from 0 to 100 for each of its integer keys.
    if ("problem" in parsed || (setting.kind === "integer" && (typeof parsed.value !== "number" || parsed.value < 0 || parsed.value > 100))) {
      setProblem(setting.kind === "integer" ? text.percent : words.choose);
      return;
    }
    setProblem(undefined);
    if (!sameValue(parsed.value, here)) onWrite(parsed.value);
  };
  const id = `grok-setting-${setting.key.replace(/[^a-z0-9]/gi, "-")}`;
  const off = busy || disabled;
  const control = (() => {
    switch (setting.kind) {
      case "boolean":
        return <input aria-describedby={`${id}-about`} checked={current === true} disabled={off} id={id} onChange={(event) => { if (event.target.checked !== here) onWrite(event.target.checked); }} type="checkbox" />;
      case "enum": {
        // `true` and `false` among the choices are the file's bare booleans; the service takes their words.
        const chosen = typeof current === "boolean" ? String(current) : typeof current === "string" ? current : "";
        return <select aria-describedby={`${id}-about`} disabled={off} id={id} onChange={(event) => onWrite(event.target.value)} value={chosen}>
          {!(setting.choices ?? []).includes(chosen) && <option value="">{words.none}</option>}
          {(setting.choices ?? []).map((choice) => <option key={choice} value={choice}>{choice}</option>)}
        </select>;
      }
      default:
        return <input aria-describedby={`${id}-about`} disabled={off} id={id} inputMode={setting.kind === "integer" ? "numeric" : undefined} onBlur={commit} onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => { if (event.key === "Enter") commit(); if (event.key === "Escape") { event.stopPropagation(); setDraft(editable(setting, current)); } }} type="text" value={draft} />;
    }
  })();
  const inEffect = from !== undefined
    ? `${shown(effective)} · ${words.from(from)}`
    : effective !== undefined ? `${shown(effective)} · ${words.defaultValue}` : text.grokDefault;
  return <li className={`claude-setting${here === undefined ? " is-inherited" : ""}`}>
    <div className="claude-setting-top">
      <label htmlFor={id}><code>{setting.key}</code></label>
      <span className="claude-setting-control">{control}</span>
    </div>
    <p className="claude-setting-about" id={`${id}-about`}>{agentSettingText(locale, setting.description)}</p>
    {takesEffect && <p className="claude-setting-about">{takesEffect}</p>}
    <p className="claude-setting-state">
      <span>{words.inEffect(inEffect)}</span>
      {here === undefined ? <em>{words.notSet}</em> : <button className="text-button" disabled={off} onClick={() => onWrite(null)} type="button">{words.clear}</button>}
      {busy && <em>{words.saving}</em>}
    </p>
    {ignored !== undefined && <p className="claude-setting-about">{text.ignored(ignored)}</p>}
    {problem && <p className="claude-setting-problem" role="alert">{problem}</p>}
    {outcome && <p className={`claude-setting-outcome${outcome.warning ? " is-warning" : ""}`} role="status">{outcome.words}</p>}
  </li>;
}
