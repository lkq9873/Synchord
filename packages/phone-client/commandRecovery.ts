import type { PhoneCommandCheckpoint } from "./operations";
import type { PhoneImageAttachment } from "../../apps/desktop/src/phoneContract";
import { phoneImages } from "./images";

const bytes = (value: string) => new TextEncoder().encode(value).length;
export const savedId = (value: unknown, limit = 512): value is string => typeof value === "string" && !!value && bytes(value) <= limit && !/[\p{Cc}\p{Cs}]/u.test(value);
export const savedWords = (value: unknown, limit: number): value is string => typeof value === "string" && bytes(value) <= limit && !/[\p{Cs}\x00]/u.test(value);
export function savedObject(value: unknown, keys?: readonly string[]): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value) || (keys && Object.keys(value).some((key) => !keys.includes(key)))) invalid();
  return value as Record<string, unknown>;
}
function invalid(): never { throw new Error("Invalid saved phone command."); }
const methods = ["turn.start", "turn.steer", "turn.cancel", "approval.respond", "input.respond", "task.stop", "task.message", "workflow.stop", "session.create", "session.configure", "session.update", "session.delete",
  "run.stop", "run.judge", "run.resume", "run.retryReview", "run.adopt", "run.discard", "run.speak"];
export const CONTROL_RECORD_LIMIT = 256 * 1024;

/** Only the scalar/choice values produced by phone question controls. Request-
 * specific requirements and offered choices are still checked by the desktop. */
export function savedInputValues(raw: unknown): Record<string, string | number | boolean | string[]> {
  const value = savedObject(raw);
  if (Object.keys(value).length > 128) invalid();
  for (const [key, item] of Object.entries(value)) {
    if (!savedId(key, 1024) || !(typeof item === "boolean" || (typeof item === "number" && Number.isFinite(item))
      || savedWords(item, 16384) || (Array.isArray(item) && item.length <= 128 && item.every((s) => savedWords(s, 16384))))) invalid();
  }
  if (bytes(JSON.stringify(value)) > CONTROL_RECORD_LIMIT) invalid();
  return JSON.parse(JSON.stringify(value));
}

/** Strict allowlist for the immutable, submitted requests that may be restored.
 * It carries no auth token, provider URI, transport override or arbitrary RPC. */
export function readPhoneCommand(raw: unknown): PhoneCommandCheckpoint {
  const v = savedObject(raw, ["version", "method", "id", "encodedParams", "owner", "firstSentAt", "unknown"]);
  const owner = savedObject(v.owner, ["bootId", "connectionId"]);
  if (v.version !== 1 || typeof v.method !== "string" || !methods.includes(v.method) || !savedId(v.id) || !savedId(owner.bootId) || !savedId(owner.connectionId)
    || !Number.isSafeInteger(v.firstSentAt) || Number(v.firstSentAt) < 0 || typeof v.unknown !== "boolean" || typeof v.encodedParams !== "string"
    || v.encodedParams.length > (v.method === "turn.start" ? 12 * 1024 * 1024 : CONTROL_RECORD_LIMIT)) invalid();
  const p = savedObject(JSON.parse(v.encodedParams));
  switch (v.method) {
    case "turn.start": case "turn.steer": case "task.message": {
      savedObject(p, v.method === "turn.start" ? ["sessionId", "prompt", "attachments"] : v.method === "turn.steer" ? ["sessionId", "turnId", "prompt"] : ["sessionId", "taskId", "prompt"]);
      if (!savedId(p.sessionId) || !savedWords(p.prompt, 32768)) invalid();
      if (v.method === "turn.start") {
        if (!(p.attachments === undefined ? [] : phoneImages(p.attachments as PhoneImageAttachment[])).length && !p.prompt.trim()) invalid();
      } else if (!p.prompt.trim() || (v.method === "turn.steer" ? !savedId(p.turnId) : !savedId(p.taskId, 1024))) invalid();
      break;
    }
    case "session.update": {
      savedObject(p, ["sessionId", "title", "favorite", "archived"]);
      const changes = ["title", "favorite", "archived"].filter((key) => p[key] !== undefined);
      if (!savedId(p.sessionId) || changes.length !== 1 || (p.title !== undefined && (!savedWords(p.title, 1024) || !p.title.trim()))
        || (p.favorite !== undefined && typeof p.favorite !== "boolean") || (p.archived !== undefined && typeof p.archived !== "boolean")) invalid();
      break;
    }
    case "session.delete":
      savedObject(p, ["sessionId"]);
      if (!savedId(p.sessionId)) invalid();
      break;
    case "turn.cancel": case "task.stop":
      savedObject(p, v.method === "turn.cancel" ? ["sessionId", "turnId"] : ["sessionId", "taskId"]);
      if (!savedId(p.sessionId) || (v.method === "turn.cancel" ? !savedId(p.turnId) : !savedId(p.taskId, 1024))) invalid();
      break;
    case "approval.respond": {
      savedObject(p, ["requestId", "response"]);
      const r = savedObject(p.response, ["optionId", "feedback"]);
      if (!savedId(p.requestId) || (r.optionId !== undefined && !savedId(r.optionId, 1024))
        || (r.feedback !== undefined && (!r.optionId || !savedWords(r.feedback, 16384) || [...r.feedback].length > 4096))) invalid();
      break;
    }
    case "input.respond": {
      savedObject(p, ["requestId", "response"]);
      const r = savedObject(p.response, ["action", "values", "clarification"]);
      if (!savedId(p.requestId) || typeof r.action !== "string" || !["accept", "decline", "cancel"].includes(r.action)) invalid();
      const values = savedInputValues(r.values);
      if (r.action !== "accept" && Object.keys(values).length) invalid();
      if (r.clarification !== undefined && (r.action !== "accept" || Object.keys(values).length || !savedWords(r.clarification, 2000)
        || !r.clarification.trim() || [...r.clarification].length > 500)) invalid();
      break;
    }
    case "workflow.stop":
      savedObject(p, ["runId", "workflowRevision"]);
      if (!savedId(p.runId) || !Number.isSafeInteger(p.workflowRevision) || Number(p.workflowRevision) < 0) invalid();
      break;
    case "session.create":
      savedObject(p, ["workspacePath", "agent", "model", "reasoningEffort", "permissionMode", "acknowledged"]);
      if (!savedId(p.workspacePath, 4096) || typeof p.agent !== "string" || !["codex", "claude", "antigravity", "grok", "muse"].includes(p.agent)
        || ["model", "reasoningEffort", "permissionMode"].some((key) => p[key] !== undefined && !savedId(p[key], 4096))
        || (p.acknowledged !== undefined && typeof p.acknowledged !== "boolean")) invalid();
      break;
    case "run.stop": case "run.judge": case "run.resume": case "run.retryReview": case "run.discard": case "run.adopt":
      savedObject(p, v.method === "run.stop" || v.method === "run.adopt" ? ["runId", "memberId"] : ["runId"]);
      if (!savedId(p.runId) || (p.memberId !== undefined && !savedId(p.memberId)) || (v.method === "run.adopt" && p.memberId === undefined)) invalid();
      break;
    case "run.speak":
      savedObject(p, ["runId", "memberId", "requestId", "message"]);
      if (!savedId(p.runId) || !savedId(p.memberId) || !savedId(p.requestId) || (p.message !== null && !savedWords(p.message, 64 * 1024))) invalid();
      break;
    case "session.configure":
      savedObject(p, ["sessionId", "configId", "value"]);
      if (!savedId(p.sessionId) || typeof p.configId !== "string" || !["model", "reasoning_effort"].includes(p.configId) || !savedId(p.value, 4096)) invalid();
      break;
  }
  if (JSON.stringify(p) !== v.encodedParams) invalid();
  return { version: 1, method: v.method as PhoneCommandCheckpoint["method"], id: v.id, encodedParams: v.encodedParams,
    owner: { bootId: owner.bootId, connectionId: owner.connectionId }, firstSentAt: Number(v.firstSentAt), unknown: v.unknown };
}
