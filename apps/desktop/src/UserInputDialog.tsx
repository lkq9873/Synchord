import { useState } from "react";
import type { UserInputRequest } from "./generated/UserInputRequest";
import type { UserInputResponse } from "./generated/UserInputResponse";
import { agentFormText } from "./agentdText";
import { useModalBehavior } from "./modalBehavior";
import { useLocale, useUiText } from "./locale";
import { CHAT_ABOUT_THIS, inputValid, planInterview, setInputValue } from "./inputValues";
export { inputValid } from "./inputValues";
type Values = UserInputResponse["values"];
export function UserInputDialog({ request, agent, agentName, sending, failed, onAnswer }: {
  /** The asking conversation's Agent, by id: Grok Build's plan mode has ways out of its own. */
  request: UserInputRequest; agent?: string; agentName: string; sending: boolean; failed: boolean; onAnswer: (answer: UserInputResponse) => void;
}) {
  const copy = useUiText().userInput;
  const locale = useLocale();
  const say = (text: string) => agentFormText(locale, text);
  const [values, setValues] = useState<Values>({});
  const ref = useModalBehavior(true, () => { if (!sending) onAnswer({ action: "cancel", values: {} }); }, request.inputId);
  const set = (id: string, value: Values[string] | undefined) => setValues((old) => setInputValue(request.fields, old, id, value));
  const valid = inputValid(request.fields, values) && (request.fields.length === 0 || Object.keys(values).length > 0);
  // A page an MCP server asks the person to visit: opened only on their word.
  const [opened, setOpened] = useState(false);
  // The Agent's own words for "let me explain": a reply instead of answers.
  const [explaining, setExplaining] = useState<string>();
  const page = request.url ? (() => { try { return new URL(request.url); } catch { return undefined; } })() : undefined;
  const interview = planInterview(agent, request);
  // A choice's preview (Grok Build's code snippets): the one focused, else the one chosen, shown beside the choices.
  const [focused, setFocused] = useState<Record<string, string>>({});
  const preview = (f: UserInputRequest["fields"][number]) => {
    if (f.kind !== "single_select") return undefined;
    const value = focused[f.id] ?? (typeof values[f.id] === "string" ? values[f.id] as string : undefined);
    return f.choices.find((choice) => choice.value === value)?.preview;
  };
  return <div className="dialog-backdrop" role="presentation"><div className="user-input-dialog" role="dialog" aria-modal="true" aria-labelledby="user-input-title" ref={ref} tabIndex={-1}>
    <header className="daily-dialog-heading"><div><span className="kicker">{agentName} · {copy.title}</span><h2 id="user-input-title">{say(request.title)}</h2>{request.subagent && <p className="user-input-asker">{copy.askedBySubagent(request.subagent)}</p>}{request.askedBy && <p className="user-input-asker">{copy.askedBy(request.askedBy)}</p>}</div></header>
    {page && <div className="user-input-page">
      <p>{copy.page}</p>
      <p className="user-input-url"><strong>{page.host}</strong><code title={request.url}>{request.url}</code></p>
      {failed && <p role="alert">{copy.failed}</p>}
      <div className="approval-actions">
        <button type="button" className="button ghost" disabled={sending} onClick={() => onAnswer({ action: "cancel", values: {} })}>{copy.cancel}</button>
        <button type="button" className="button secondary" disabled={sending} onClick={() => onAnswer({ action: "decline", values: {} })}>{copy.decline}</button>
        <button type="button" className={`button ${opened ? "secondary" : "primary"}`} disabled={sending} onClick={() => { window.open(request.url, "_blank", "noopener"); setOpened(true); }}>{copy.open}</button>
        <button type="button" className={`button ${opened ? "primary" : "secondary"}`} disabled={sending} onClick={() => onAnswer({ action: "accept", values: {} })}>{copy.done}</button>
      </div>
    </div>}
    {!page && explaining !== undefined && <form className="user-input-explain" onSubmit={(event) => { event.preventDefault(); if (!sending && explaining.trim()) onAnswer({ action: "accept", values: {}, clarification: explaining.trim() }); }}>
      <p>{copy.explainHint}</p>
      <textarea aria-label={copy.explainField} autoFocus disabled={sending} maxLength={1000} rows={4} value={explaining} onChange={(event) => setExplaining(Array.from(event.target.value).slice(0, 500).join(""))} />
      {failed && <p role="alert">{copy.failed}</p>}
      <div className="approval-actions"><button type="button" className="button ghost" disabled={sending} onClick={() => setExplaining(undefined)}>{copy.backToAnswers}</button><button type="submit" className="button primary" disabled={sending || !explaining.trim()}>{copy.sendExplanation}</button></div>
    </form>}
    {!page && explaining === undefined && <>
    <form onSubmit={(event) => { event.preventDefault(); if (!sending && valid) onAnswer({ action: "accept", values }); }}>
      <div className="user-input-fields">
        {request.fields.map((f) => <fieldset disabled={sending} key={f.id}><legend>{f.alternativeTo ? copy.other : say(f.label)}{f.required ? " *" : ""}</legend>{f.alternativeTo ? <p>{copy.customHint}</p> : f.description && <p>{say(f.description)}</p>}{f.kind === "multi_select" && <p>{copy.choices.replace("{min}", String(f.minItems ?? (f.required ? 1 : 0))).replace("{max}", String(f.maxItems ?? f.choices.length))}</p>}
          {(f.kind === "single_select" || f.kind === "multi_select") ? <div className="user-input-choices">{f.choices.map((c) => <label key={c.value}><input type={f.kind === "multi_select" ? "checkbox" : "radio"} name={f.id} onFocus={() => setFocused((old) => ({ ...old, [f.id]: c.value }))} checked={f.kind === "multi_select" ? Array.isArray(values[f.id]) && (values[f.id] as string[]).includes(c.value) : values[f.id] === c.value} onChange={() => { if (f.kind === "single_select") set(f.id, c.value); else { const old = Array.isArray(values[f.id]) ? values[f.id] as string[] : []; const next = old.includes(c.value) ? old.filter((s) => s !== c.value) : [...old, c.value]; set(f.id, next.length ? next : undefined); } }} /><span><strong>{say(c.label)}</strong>{c.description && <small>{say(c.description)}</small>}</span></label>)}{preview(f) && <pre className="user-input-preview" aria-label={copy.preview}><code>{preview(f)}</code></pre>}</div>
          : f.kind === "boolean" ? <select aria-label={say(f.label)} value={values[f.id] === undefined ? "" : String(values[f.id])} onChange={(e) => set(f.id, e.target.value === "" ? undefined : e.target.value === "true")}><option value="">{copy.select}</option><option value="true">{copy.yes}</option><option value="false">{copy.no}</option></select>
          : f.kind === "text" ? <textarea aria-label={f.alternativeTo ? copy.other : f.label} maxLength={(f.maxLength ?? 4096) * 2} rows={3} value={String(values[f.id] ?? "")} onChange={(e) => set(f.id, Array.from(e.target.value).slice(0, f.maxLength ?? 4096).join("") || undefined)} />
          : <input aria-label={f.label} type="number" min={f.minimum ?? undefined} max={f.maximum ?? undefined} step={f.kind === "integer" ? 1 : "any"} value={typeof values[f.id] === "number" ? values[f.id] as number : ""} onChange={(e) => set(f.id, e.target.value === "" ? undefined : e.target.valueAsNumber)} />}
        </fieldset>)}
      </div>
      {failed && <p role="alert">{copy.failed}</p>}
      {request.clarifies && !interview && <button className="text-button user-input-explain-open" disabled={sending} onClick={() => setExplaining("")} type="button">{copy.explain}</button>}
      <div className="approval-actions"><button type="button" className="button ghost" disabled={sending} onClick={() => onAnswer({ action: "cancel", values: {} })}>{copy.cancel}</button>
        <button type="button" className="button secondary" disabled={sending} onClick={() => onAnswer({ action: "decline", values: {} })} title={interview ? copy.skipInterviewHint : undefined}>{interview ? copy.skipInterview : copy.skip}</button>
        {interview && <button type="button" className="button secondary" disabled={sending} onClick={() => onAnswer(CHAT_ABOUT_THIS)} title={copy.chatAboutThisHint}>{copy.chatAboutThis}</button>}
        <button type="submit" className="button primary" disabled={sending || !valid}>{copy.submit}</button></div>
    </form>
    </>}
  </div></div>;
}
