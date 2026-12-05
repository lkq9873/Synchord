import { useState } from "react";

import type { FieldShape, SettingShape } from "./claudeSettings";
import { settingDescription } from "./claudeSettingText";
import type { ClaudeSettingKey } from "./generated/ClaudeSettingKey";
import type { JsonValue } from "./generated/serde_json/JsonValue";
import { useLocale, useUiText } from "./locale";

type Fields = { [field: string]: JsonValue };
const isFields = (value: JsonValue | undefined): value is Fields => !!value && typeof value === "object" && !Array.isArray(value);
const fieldsOf = (value: JsonValue | undefined): Fields => isFields(value) ? value : {};

/** What a field's own box shows for the value in the file. */
function typed(field: FieldShape, value: JsonValue | undefined): string {
  if (field.kind === "string_list") return Array.isArray(value) ? value.filter((each) => typeof each === "string").join("\n") : "";
  if (field.kind === "integer") return typeof value === "number" ? String(value) : "";
  return typeof value === "string" ? value : "";
}

/**
 * A field's box read back, `undefined` taking the field out. An empty list
 * or port is no field at all, so that a list left empty never replaces
 * Auto mode's own rules with none ($defaults keeps them); the ports are the
 * service's, 1 to 65535.
 */
function parseField(field: FieldShape, box: string): { value: JsonValue | undefined } | { problem: "port" | "needed" } {
  if (field.kind === "string_list") {
    const lines = box.split("\n").map((line) => line.trim()).filter(Boolean);
    return lines.length ? { value: lines } : field.required ? { problem: "needed" } : { value: undefined };
  }
  if (field.kind === "integer") {
    const trimmed = box.trim();
    if (!trimmed) return field.required ? { problem: "needed" } : { value: undefined };
    const port = Number(trimmed);
    return /^\d+$/.test(trimmed) && port >= 1 && port <= 65535 ? { value: port } : { problem: "port" };
  }
  if (field.required) return box.trim() ? { value: box.trim() } : { problem: "needed" };
  return { value: box };
}

/** A field set to `next` -- in its place, so the file keeps its order -- or taken out. */
function withField(value: Fields, field: string, next: JsonValue | undefined): Fields {
  if (next === undefined) return Object.fromEntries(Object.entries(value).filter(([name]) => name !== field));
  return Object.hasOwn(value, field) ? Object.fromEntries(Object.entries(value).map(([name, each]) => [name, name === field ? next : each])) : { ...value, [field]: next };
}

interface Shared {
  disabled: boolean;
  /** A description in the reader's language. */
  said: (description: string) => string;
}

/**
 * An `object` setting: each field on a line of its own, set or left to the
 * Agent -- 2.1.329's `attribution`, Auto mode's rules, the sandbox with its
 * groups and its credential entries, Antigravity's proxy. A text field set
 * and left empty is a value of its own (an empty attribution hides it), so
 * being set is a box of its own; a switch or a choice is Not set or a value;
 * a list, one per line, and a port are not set when empty. A group of fields
 * is set by a box of its own too (the sandbox's `tlsTerminate` set empty is a
 * certificate authority of the proxy's own) and is set as soon as one of its
 * fields is. An object whose fields are required is written whole, once
 * they are all filled in. With no field set the key goes from the file.
 */
export function ObjectSetting({ setting, value, disabled, onWrite, describe }: {
  setting: SettingShape;
  value: JsonValue | undefined;
  disabled: boolean;
  onWrite: (value: JsonValue | null) => void;
  /** A field's description in the reader's language; Claude Code's words by default. */
  describe?: (description: string) => string;
}) {
  const text = useUiText().claudeSettings;
  const locale = useLocale();
  const said = describe ?? ((description: string) => settingDescription(locale, description));
  const fields = setting.fields ?? [];
  if (!isFields(value) && fields.some((field) => field.required)) {
    return <NewEntry action={text.write} disabled={disabled} fields={fields} id={`claude-setting-${setting.key}`} layout="rows" onAdd={onWrite} said={said} />;
  }
  return <FieldRows disabled={disabled} fields={fields} id={`claude-setting-${setting.key}`} onChange={(next) => onWrite(Object.keys(next).length ? next : null)} said={said} value={fieldsOf(value)} />;
}

function FieldRows({ fields, value, onChange, id, parent, ...shared }: Shared & {
  fields: readonly FieldShape[];
  value: Fields;
  onChange: (next: Fields) => void;
  id: string;
  /** The description of the list these fields make an entry of, which a field saying the same need not repeat. */
  parent?: string;
}) {
  return <ul className="claude-setting-fields">
    {fields.map((field) => <FieldRow {...shared} current={value[field.key]} field={field} id={`${id}-${field.key}`} key={field.key}
      onChange={(next) => onChange(withField(value, field.key, next))} quiet={field.description === parent} />)}
  </ul>;
}

type RowProps = Shared & {
  field: FieldShape;
  current: JsonValue | undefined;
  onChange: (next: JsonValue | undefined) => void;
  id: string;
  quiet?: boolean;
};

function FieldRow(props: RowProps) {
  if (props.field.kind === "object") return <GroupRow {...props} />;
  if (props.field.kind === "object_list") return <EntriesRow {...props} />;
  return <ValueRow {...props} />;
}

function ValueRow({ field, current, onChange, id, quiet, disabled, said }: RowProps) {
  const text = useUiText().claudeSettings;
  const written = typed(field, current);
  // A box typed in holds its words until they are written or the file
  // changes under it: a removed entry's words never land on the next one.
  const base = JSON.stringify(current ?? null);
  const [draft, setDraft] = useState<{ words: string; base: string }>();
  const [problem, setProblem] = useState<"port" | "needed">();
  const box = draft?.base === base ? draft.words : written;
  const type = (words: string) => { setDraft({ words, base }); setProblem(undefined); };
  const commit = () => {
    if (box === written) return;
    const parsed = parseField(field, box);
    if ("problem" in parsed) { setProblem(parsed.problem); return; }
    if (JSON.stringify(parsed.value ?? null) !== base) onChange(parsed.value);
  };
  const set = current !== undefined;
  const optionalText = field.kind === "string" && !field.required;
  const control = (() => {
    switch (field.kind) {
      case "boolean":
        return <select disabled={disabled} id={id} onChange={(event) => onChange(event.target.value === "" ? undefined : event.target.value === "true")} value={typeof current === "boolean" ? String(current) : ""}>
          {!field.required && <option value="">{text.unset}</option>}
          <option value="true">{text.on}</option>
          <option value="false">{text.off}</option>
        </select>;
      case "enum":
        return <select disabled={disabled} id={id} onChange={(event) => onChange(event.target.value === "" ? undefined : event.target.value)} value={typeof current === "string" ? current : ""}>
          {(!field.required || typeof current !== "string") && <option value="">{text.unset}</option>}
          {(field.choices ?? []).map((choice) => <option key={choice} value={choice}>{choice}</option>)}
        </select>;
      case "string_list":
        return <textarea aria-label={field.key} disabled={disabled} id={id} onBlur={commit} onChange={(event) => type(event.target.value)} placeholder={text.listHint} rows={2} spellCheck={false} value={box} />;
      default:
        return <input aria-label={field.key} disabled={disabled || (optionalText && !set)} id={id} inputMode={field.kind === "integer" ? "numeric" : undefined} onBlur={commit} onChange={(event) => type(event.target.value)}
          onKeyDown={(event) => { if (event.key === "Enter") commit(); }} placeholder={set || field.required ? "" : text.unset} spellCheck={false} type="text" value={box} />;
    }
  })();
  return <li>
    <div className="claude-setting-top">
      {optionalText
        ? <label className="claude-setting-field-set"><input aria-label={text.fieldSet(field.key)} checked={typeof current === "string"} disabled={disabled}
            onChange={(event) => { setDraft(undefined); onChange(event.target.checked ? box : undefined); }} type="checkbox" /><code>{field.key}</code></label>
        : <label htmlFor={id}><code>{field.key}</code></label>}
      <span className="claude-setting-control">{control}</span>
    </div>
    {!quiet && <p className="claude-setting-about">{said(field.description)}</p>}
    {problem && <p className="claude-setting-problem" role="alert">{problem === "port" ? text.port : text.needed}</p>}
  </li>;
}

/** A group of fields inside a setting (the sandbox's `filesystem`, `network`, `tlsTerminate`). */
function GroupRow({ field, current, onChange, id, disabled, said }: RowProps) {
  const text = useUiText().claudeSettings;
  const value = isFields(current) ? current : undefined;
  const fields = field.fields ?? [];
  const whole = fields.some((each) => each.required);
  return <li className="claude-setting-group">
    <div className="claude-setting-top">
      {whole && !value
        ? <span><code>{field.key}</code></span>
        : <label className="claude-setting-field-set"><input aria-label={text.fieldSet(field.key)} checked={value !== undefined} disabled={disabled}
            onChange={(event) => onChange(event.target.checked ? {} : undefined)} type="checkbox" /><code>{field.key}</code></label>}
    </div>
    <p className="claude-setting-about">{said(field.description)}</p>
    {whole && !value
      ? <NewEntry action={text.write} disabled={disabled} fields={fields} id={id} layout="rows" onAdd={onChange} said={said} />
      : <FieldRows disabled={disabled} fields={fields} id={id} onChange={onChange} said={said} value={value ?? {}} />}
  </li>;
}

/**
 * A list of entries made of fields (the sandbox's credential files and
 * variables): each entry's fields where they can be changed, a button to
 * take it away, and a line to add one with its required fields. The last one
 * taken away takes the list.
 */
function EntriesRow({ field, current, onChange, id, disabled, said }: RowProps) {
  const text = useUiText().claudeSettings;
  const fields = field.fields ?? [];
  const entries = Array.isArray(current) ? current.filter(isFields) : [];
  const name = fields.find((each) => each.required && each.kind === "string");
  const label = (entry: Fields) => { const named = name && entry[name.key]; return typeof named === "string" && named ? named : field.key; };
  const write = (next: Fields[]) => onChange(next.length ? next : undefined);
  return <li className="claude-setting-group">
    <div className="claude-setting-top"><span><code>{field.key}</code></span></div>
    <p className="claude-setting-about">{said(field.description)}</p>
    {entries.length > 0 && <ul className="claude-setting-entries">
      {entries.map((entry, index) => <li className="claude-setting-entry" key={index}>
        <FieldRows disabled={disabled} fields={fields} id={`${id}-${index}`} onChange={(next) => write(entries.map((each, at) => at === index ? next : each))} parent={field.description} said={said} value={entry} />
        <button aria-label={text.mapRemove(label(entry))} className="button ghost compact" disabled={disabled} onClick={() => write(entries.filter((_, at) => at !== index))} title={text.mapRemove(label(entry))} type="button">×</button>
      </li>)}
    </ul>}
    <NewEntry action={text.mapAdd} disabled={disabled} fields={fields} id={`${id}-new`} layout="line" onAdd={(entry) => write([...entries, entry])} said={said} />
  </li>;
}

/**
 * The required fields of an object or of a list's entry, written together
 * once each is filled in: on a line of their own for a list (as a skill's
 * listing is added), or as rows with what each is for when they are the
 * object itself.
 */
function NewEntry({ fields, action, onAdd, id, layout, disabled, said }: Shared & {
  fields: readonly FieldShape[];
  action: string;
  onAdd: (entry: Fields) => void;
  id: string;
  layout: "line" | "rows";
}) {
  const needed = fields.filter((each) => each.required);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const valueOf = (each: FieldShape) => drafts[each.key] ?? (each.kind === "enum" ? each.choices?.[0] ?? "" : "");
  const ready = needed.every((each) => valueOf(each).trim() !== "");
  const add = () => {
    if (!ready || disabled) return;
    onAdd(Object.fromEntries(needed.map((each) => [each.key, each.kind === "enum" ? valueOf(each) : valueOf(each).trim()])));
    setDrafts({});
  };
  const control = (each: FieldShape) => {
    const change = (words: string) => setDrafts((now) => ({ ...now, [each.key]: words }));
    return each.kind === "enum"
      ? <select aria-label={each.key} disabled={disabled} id={`${id}-${each.key}`} key={each.key} onChange={(event) => change(event.target.value)} value={valueOf(each)}>
          {(each.choices ?? []).map((choice) => <option key={choice} value={choice}>{choice}</option>)}
        </select>
      : <input aria-label={each.key} disabled={disabled} id={`${id}-${each.key}`} key={each.key} onChange={(event) => change(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") add(); }}
          placeholder={each.key} spellCheck={false} type="text" value={valueOf(each)} />;
  };
  const button = <button className="button secondary compact" disabled={disabled || !ready} onClick={add} type="button">{action}</button>;
  if (layout === "line") return <div className="claude-setting-map-add claude-setting-new">{needed.map(control)}{button}</div>;
  return <div className="claude-setting-new">
    <ul className="claude-setting-fields">
      {needed.map((each) => <li key={each.key}>
        <div className="claude-setting-top">
          <label htmlFor={`${id}-${each.key}`}><code>{each.key}</code></label>
          <span className="claude-setting-control">{control(each)}</span>
        </div>
        <p className="claude-setting-about">{said(each.description)}</p>
      </li>)}
    </ul>
    <div className="claude-setting-new-actions">{button}</div>
  </div>;
}

/**
 * A `string_map` setting (2.1.329's `skillOverrides`): names the person
 * writes, each with one of the key's choices, one row each, and a row to add
 * another. The last one removed takes the key from the file.
 */
export function MapSetting({ setting, value, disabled, onWrite }: {
  setting: ClaudeSettingKey;
  value: JsonValue | undefined;
  disabled: boolean;
  onWrite: (value: JsonValue | null) => void;
}) {
  const text = useUiText().claudeSettings;
  const entries = Object.entries(fieldsOf(value)).filter((entry): entry is [string, string] => typeof entry[1] === "string");
  const choices = setting.choices ?? [];
  const [name, setName] = useState("");
  const [choice, setChoice] = useState(choices.at(-1) ?? "");
  const write = (next: [string, string][]) => onWrite(next.length ? Object.fromEntries(next) : null);
  const add = () => {
    const trimmed = name.trim();
    if (!trimmed || !choice) return;
    write([...entries.filter(([each]) => each !== trimmed), [trimmed, choice]]);
    setName("");
  };
  const picker = (label: string, current: string, onChoose: (value: string) => void) =>
    <select aria-label={label} disabled={disabled} onChange={(event) => onChoose(event.target.value)} value={current}>
      {choices.map((each) => <option key={each} value={each}>{each}</option>)}
    </select>;
  return <div className="claude-setting-map">
    {entries.length === 0
      ? <p className="claude-setting-about">{text.mapNone}</p>
      : <ul>{entries.map(([each, current]) => <li key={each}>
        <code>{each}</code>
        {picker(each, current, (next) => write(entries.map(([other, was]) => [other, other === each ? next : was])))}
        <button aria-label={text.mapRemove(each)} className="button ghost compact" disabled={disabled} onClick={() => write(entries.filter(([other]) => other !== each))} title={text.mapRemove(each)} type="button">×</button>
      </li>)}</ul>}
    <div className="claude-setting-map-add">
      <input aria-label={text.mapName} disabled={disabled} onChange={(event) => setName(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") add(); }} placeholder={text.mapName} spellCheck={false} type="text" value={name} />
      {picker(text.mapChoice, choice, setChoice)}
      <button className="button secondary compact" disabled={disabled || !name.trim()} onClick={add} type="button">{text.mapAdd}</button>
    </div>
  </div>;
}
