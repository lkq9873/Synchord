import { useId, useState, type FormEvent } from "react";

import type { McpAddSupport } from "./generated/McpAddSupport";
import type { McpNamedValue } from "./generated/McpNamedValue";
import type { ExtensionScope } from "./generated/ExtensionScope";
import type { McpServerSpec } from "./generated/McpServerSpec";
import { useUiText } from "./locale";

export type McpDraft = { name: string; type: "stdio" | "http"; command: string; args: string; env: string; url: string; headers: string; scope: ExtensionScope };
export type McpDraftError = "name" | "taken" | "command" | "args" | "env" | "url" | "headers";

// The rules agentd applies before giving the Agent's CLI anything.
const NAME = /^(?!-)[A-Za-z0-9._-]{1,64}$/;
const ENV_NAME = /^[A-Za-z_][A-Za-z0-9_]{0,127}$/;
const HEADER_NAME = /^[A-Za-z0-9-]{1,128}$/;
const CONTROL = /[\u0000-\u001f\u007f]/;

function lines(text: string) { return text.split(/\r?\n/).map((line) => line.trim()).filter(Boolean); }

function pairs(text: string, separator: string): McpNamedValue[] | undefined {
  const values: McpNamedValue[] = [];
  for (const line of lines(text)) {
    const at = line.indexOf(separator);
    if (at <= 0) return undefined;
    values.push({ name: line.slice(0, at).trim(), value: line.slice(at + 1).trim() });
  }
  return values;
}

/** The server as the Agent's CLI is given it, or what is wrong with the draft.
 * `listed` is the Agent's reported servers, when that listing is whole. */
export function checkMcpDraft(draft: McpDraft, support: McpAddSupport, listed?: readonly string[]): { server: McpServerSpec } | { error: McpDraftError } {
  const name = draft.name.trim();
  if (!NAME.test(name)) return { error: "name" };
  if (listed?.includes(name)) return { error: "taken" };
  if (draft.type === "stdio") {
    const command = draft.command.trim();
    if (!command || command.startsWith("-") || command.length > 4096 || CONTROL.test(command)) return { error: "command" };
    const args = lines(draft.args);
    if (args.length > 64 || args.some((arg) => arg.length > 4096)) return { error: "args" };
    const env = pairs(draft.env, "=");
    if (!env || env.length > 64 || env.some(({ name: key, value }) => !ENV_NAME.test(key) || value.length > 4096 || CONTROL.test(value))) return { error: "env" };
    return { server: { type: "stdio", command, args, env } };
  }
  const url = draft.url.trim();
  if (!/^https?:\/\/\S+$/.test(url) || url.length > 2048 || CONTROL.test(url)) return { error: "url" };
  const headers = support.headers ? pairs(draft.headers, ":") : [];
  if (!headers || headers.length > 32 || headers.some(({ name: key, value }) => !HEADER_NAME.test(key) || !value || value.length > 4096 || CONTROL.test(value))) return { error: "headers" };
  return { server: { type: "http", url, headers } };
}

/** Adding an MCP server with the Agent's own CLI. The draft stays until the
 * Agent has taken it, so a refused one can be corrected and sent again. */
export function AddMcpServerForm({ support, listed, blocked, busy, pending, onAdd, onCancel }: {
  support: McpAddSupport;
  listed?: readonly string[];
  /** The Agent's CLI replaces a server of the same name, and its list is not known. */
  blocked: boolean;
  busy: boolean;
  pending: boolean;
  onAdd: (name: string, server: McpServerSpec, scope: ExtensionScope) => void;
  onCancel: () => void;
}) {
  const copy = useUiText().toolsExtensions;
  const text = copy.mcpAdd;
  const id = useId();
  const [draft, setDraft] = useState<McpDraft>(() => ({ name: "", type: "stdio", command: "", args: "", env: "", url: "", headers: "", scope: support.scopes[0] ?? "user" }));
  const [error, setError] = useState<McpDraftError>();
  const set = (patch: Partial<McpDraft>) => { setDraft((current) => ({ ...current, ...patch })); setError(undefined); };
  function submit(event: FormEvent) {
    event.preventDefault();
    if (busy || blocked) return;
    const checked = checkMcpDraft(draft, support, listed);
    if ("error" in checked) { setError(checked.error); return; }
    onAdd(draft.name.trim(), checked.server, draft.scope);
  }
  const field = (key: string) => `${id}-${key}`;
  return <form className="mcp-add-form" aria-label={text.title} onSubmit={submit} noValidate>
    <strong>{text.title}</strong>
    {blocked && <p role="status">{text.unlisted}</p>}
    <div className="mcp-add-row">
      <div className="mcp-add-field">
        <label htmlFor={field("name")}>{text.name}</label>
        <input id={field("name")} value={draft.name} onChange={(event) => set({ name: event.target.value })} autoComplete="off" spellCheck={false} placeholder="github" />
      </div>
      <div className="mcp-add-field">
        <label htmlFor={field("type")}>{text.type}</label>
        <select id={field("type")} value={draft.type} onChange={(event) => set({ type: event.target.value as McpDraft["type"] })}>
          <option value="stdio">{text.stdio}</option>
          <option value="http">{text.http}</option>
        </select>
      </div>
    </div>
    {draft.type === "stdio" ? <>
      <label htmlFor={field("command")}>{text.command}</label>
      <input id={field("command")} value={draft.command} onChange={(event) => set({ command: event.target.value })} autoComplete="off" spellCheck={false} placeholder="npx" />
      <label htmlFor={field("args")}>{text.args}</label>
      <textarea id={field("args")} rows={2} value={draft.args} onChange={(event) => set({ args: event.target.value })} spellCheck={false} aria-describedby={field("args-hint")} />
      <small id={field("args-hint")}>{text.argsHint}</small>
      <label htmlFor={field("env")}>{text.env}</label>
      <textarea id={field("env")} rows={2} value={draft.env} onChange={(event) => set({ env: event.target.value })} spellCheck={false} aria-describedby={field("env-hint")} placeholder="API_KEY=…" />
      <small id={field("env-hint")}>{text.envHint}</small>
    </> : <>
      <label htmlFor={field("url")}>{text.url}</label>
      <input id={field("url")} value={draft.url} onChange={(event) => set({ url: event.target.value })} autoComplete="off" spellCheck={false} placeholder="https://example.com/mcp" />
      {support.headers ? <>
        <label htmlFor={field("headers")}>{text.headers}</label>
        <textarea id={field("headers")} rows={2} value={draft.headers} onChange={(event) => set({ headers: event.target.value })} spellCheck={false} aria-describedby={field("headers-hint")} placeholder="Authorization: Bearer …" />
        <small id={field("headers-hint")}>{text.headersHint}</small>
      </> : <small>{text.noHeaders}</small>}
    </>}
    {support.scopes.length > 1 && <>
      <label htmlFor={field("scope")}>{text.scope}</label>
      <select id={field("scope")} value={draft.scope} onChange={(event) => set({ scope: event.target.value as ExtensionScope })}>
        {support.scopes.map((scope) => <option key={scope} value={scope}>{copy.manageScopes[scope]} · {text.scopeHints[scope]}</option>)}
      </select>
    </>}
    <small>{text.stored}</small>
    {error && <p className="mcp-add-error" role="alert">{text.errors[error].replace("{name}", draft.name.trim())}</p>}
    <div className="extension-management-actions">
      <button className="button primary compact" type="submit" disabled={busy || blocked}>{text.submit}</button>
      <button className="button ghost compact" type="button" onClick={onCancel} disabled={pending}>{text.cancel}</button>
      {pending && <span role="status">{copy.applying}</span>}
    </div>
  </form>;
}
