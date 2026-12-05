import type { PhoneState, PhoneCreateSessionParams } from "../../../desktop/src/phoneContract";
import type { PhoneCommandCheckpoint } from "../../../../packages/phone-client/operations";
import { CONTROL_RECORD_LIMIT, readPhoneCommand, savedId, savedInputValues, savedObject, savedWords } from "../../../../packages/phone-client/commandRecovery";

export type NewConversationDraft = Omit<PhoneCreateSessionParams, "agent"> & { agent: PhoneCreateSessionParams["agent"] | "" };
export type ControlContext = { sessionId?: string; title?: string; choice?: string };
export type SavedControl = { key: string; draft?: unknown; intent?: PhoneCommandCheckpoint; context?: ControlContext };
export const isControl = (key: string) => key === "session.create" || /^(approval:|input:|task\.message:|task\.stop:|workflow\.stop:|cancel:|config:)/.test(key);
function invalid(): never { throw new Error("Invalid saved phone form."); }
const emptyOrId = (value: unknown, limit: number) => value === "" || savedId(value, limit);

export function controlKey(intent: PhoneCommandCheckpoint): string {
  const p = JSON.parse(intent.encodedParams);
  switch (intent.method) {
    case "approval.respond": return `approval:${p.requestId}`;
    case "input.respond": return `input:${p.requestId}`;
    case "turn.cancel": return `cancel:${p.sessionId}:${p.turnId}`;
    case "task.message": case "task.stop": return `${intent.method}:${p.sessionId}:${p.taskId}`;
    case "workflow.stop": return `workflow.stop:${p.runId}`;
    case "session.create": return "session.create";
    case "session.configure": return `config:${p.sessionId}:${p.configId}`;
    default: return invalid();
  }
}

/** Form-specific allowlists; an arbitrary object cannot become durable content. */
export function copyControlDraft(key: string, value: unknown): unknown {
  if (value === undefined) return undefined;
  if (key.startsWith("approval:")) {
    if (!savedWords(value, 16384) || [...value].length > 4096) invalid();
    return value;
  }
  if (key.startsWith("task.message:")) { if (!savedWords(value, 32768)) invalid(); return value; }
  if (key.startsWith("input:")) {
    const d = savedObject(value, ["values", "clarification"]);
    if (!savedWords(d.clarification, 2000) || [...d.clarification].length > 500) invalid();
    return { values: savedInputValues(d.values), clarification: d.clarification };
  }
  if (key === "session.create") {
    const d = savedObject(value, ["workspacePath", "agent", "model", "reasoningEffort", "permissionMode", "acknowledged"]);
    if (!emptyOrId(d.workspacePath, 4096) || typeof d.agent !== "string" || !["", "codex", "claude", "antigravity", "grok", "muse"].includes(d.agent)
      || ["model", "reasoningEffort", "permissionMode"].some((field) => d[field] !== undefined && !emptyOrId(d[field], 4096))
      || (d.acknowledged !== undefined && typeof d.acknowledged !== "boolean")) invalid();
    return JSON.parse(JSON.stringify(d));
  }
  return invalid();
}

export function hasControlDraft(draft: unknown): boolean {
  if (typeof draft === "string") return !!draft;
  if (!draft || typeof draft !== "object") return false;
  const d = draft as Record<string, unknown>;
  return Object.hasOwn(d, "workspacePath") || !!d.clarification || (!!d.values && Object.keys(d.values).length > 0);
}

export function readControl(raw: unknown): SavedControl {
  const v = savedObject(raw, ["key", "draft", "intent", "context"]);
  if (!savedId(v.key, 2048) || !isControl(v.key) || v.key.endsWith(":")) invalid();
  const intent = v.intent === undefined ? undefined : readPhoneCommand(v.intent);
  if (intent && controlKey(intent) !== v.key) invalid();
  const draft = copyControlDraft(v.key, v.draft);
  if (!intent && !hasControlDraft(draft)) invalid();
  let context: ControlContext | undefined;
  if (v.context !== undefined) {
    const c = savedObject(v.context, ["sessionId", "title", "choice"]);
    if ((c.sessionId !== undefined && !savedId(c.sessionId)) || (c.title !== undefined && !savedWords(c.title, 4096))
      || (c.choice !== undefined && !savedWords(c.choice, 4096))) invalid();
    const p = intent ? JSON.parse(intent.encodedParams) : undefined;
    if (p?.sessionId && c.sessionId !== undefined && c.sessionId !== p.sessionId) invalid();
    context = { ...c };
  }
  const result = { key: v.key, ...(draft !== undefined ? { draft } : {}), ...(intent ? { intent } : {}), ...(context ? { context } : {}) };
  if (new TextEncoder().encode(JSON.stringify(result)).length > CONTROL_RECORD_LIMIT) invalid();
  return result;
}

/** Minimal display context only. Never authorizes a retry or restores evidence. */
export function describeControl(key: string, intent: PhoneCommandCheckpoint | undefined, state?: PhoneState): ControlContext | undefined {
  const pending = state?.pending.find((item) => key === `${item.kind}:${item.requestId}`);
  if (pending) {
    const p = intent ? JSON.parse(intent.encodedParams) : undefined;
    const choice = pending.kind === "approval" ? pending.request.options.find((option) => option.optionId === p?.response?.optionId)?.label : undefined;
    return { sessionId: pending.request.sessionId, title: pending.request.title, ...(choice ? { choice } : {}) };
  }
  const p = intent ? JSON.parse(intent.encodedParams) : undefined;
  for (const group of state?.tasks ?? []) for (const task of group.tasks?.items ?? []) {
    if (key === `task.message:${group.sessionId}:${task.id}` || key === `task.stop:${group.sessionId}:${task.id}`) return { sessionId: group.sessionId, title: task.description || task.id };
  }
  const workflow = state?.workflows.runs.find((run) => key === `workflow.stop:${run.id}`);
  if (workflow) return { title: workflow.name };
  if (p?.sessionId) {
    const title = !key.startsWith("task.") ? state?.catalog?.sessions.find((s) => s.sessionId === p.sessionId)?.title : undefined;
    return { sessionId: p.sessionId, ...(title ? { title } : {}) };
  }
  return undefined;
}
