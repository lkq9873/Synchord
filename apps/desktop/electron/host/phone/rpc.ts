import type { PhoneRpcRequest, PhoneRpcResponse, PhoneSideName } from "../../../src/phoneContract";
import { AgentdRpcError } from "../agentdBridge";
import { PhoneError, UUID, invalidRequest, objectFields } from "./policy";
import type { PhoneReadModel } from "./readModel";

export const REPLY_LIMIT = 16 * 1024 * 1024;
export class PhoneRpcFailure extends Error {
  constructor(readonly code: number, message: string) { super(message); }
}
export function rpcRequest(body: unknown): PhoneRpcRequest {
  const rpc = objectFields(body, ["jsonrpc", "id", "method", "params"]);
  if (rpc.jsonrpc !== "2.0" || typeof rpc.id !== "string" || !UUID.test(rpc.id)
    || typeof rpc.method !== "string" || !rpc.method || rpc.method.length > 128
    || !rpc.params || typeof rpc.params !== "object" || Array.isArray(rpc.params)) invalidRequest();
  return rpc as PhoneRpcRequest;
}
export function identifier(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && Buffer.byteLength(value) <= 128 && !/[\p{Cc}\p{Cs}]/u.test(value);
}
const integer = (value: unknown) => Number.isSafeInteger(value) && Number(value) >= 0;
/** A Windows desktop's two services, by where they run (`PhoneSide`). */
export const sideName = (value: unknown): value is PhoneSideName => value === "wsl" || value === "windows";

export function params(value: unknown, fields: string[], required: string[] = fields): Record<string, unknown> {
  try {
    const result = objectFields(value, fields);
    if (required.some((key) => result[key] === undefined)) invalidRequest();
    return result;
  } catch { throw new PhoneRpcFailure(-32602, "Invalid parameters for this phone method."); }
}
function session(value: unknown, extra: string[] = []): Record<string, unknown> {
  const result = params(value, ["sessionId", ...extra]);
  if (!identifier(result.sessionId)) throw new PhoneRpcFailure(-32602, "Invalid sessionId.");
  return result;
}
export function rpcError(id: string, cause: unknown): PhoneRpcResponse {
  const error = cause instanceof PhoneRpcFailure ? cause : cause instanceof AgentdRpcError
    ? { code: cause.code, message: cause.code === -32601
      ? "The installed service does not support this method. Update it from the desktop."
      : "Synchord could not complete this request. Check the desktop." }
    : { code: -32603, message: "Synchord could not complete this phone request. Check the desktop." };
  return { jsonrpc: "2.0", id, error: { code: error.code, message: error.message } };
}
export function rpcResult(id: string, result: unknown): PhoneRpcResponse {
  const reply: PhoneRpcResponse = { jsonrpc: "2.0", id, result };
  return Buffer.byteLength(JSON.stringify(reply)) <= REPLY_LIMIT ? reply
    : rpcError(id, new PhoneRpcFailure(-32045, "The response exceeds the phone capacity. Read a smaller page on the desktop."));
}
/** Fixed literal dispatch, never a client-selected bridge method. */
export async function readRpc(model: PhoneReadModel, request: PhoneRpcRequest): Promise<PhoneRpcResponse> {
  try {
    let result: unknown;
    switch (request.method) {
      case "session.list": params(request.params, []); result = await model.list(); break;
      case "agent.list": {
        // A folder's side's Agents, for a new conversation there; a side's, for its accounts; none, the side in front's.
        const p = params(request.params, ["workspacePath", "side"], []);
        if (p.workspacePath !== undefined && (typeof p.workspacePath !== "string" || !p.workspacePath)) throw new PhoneRpcFailure(-32602, "Invalid parameters for this phone method.");
        if (p.side !== undefined && (!sideName(p.side) || p.workspacePath !== undefined)) throw new PhoneRpcFailure(-32602, "Invalid parameters for this phone method.");
        result = { agents: await model.phoneAgents(sideName(p.side) ? { side: p.side } : p.workspacePath as string | undefined) };
        break;
      }
      case "session.inspect": { const p = session(request.params); result = await model.inspect(p.sessionId as string); break; }
      case "session.events": {
        const p = session(request.params, ["afterSeq"]);
        if (!integer(p.afterSeq)) throw new PhoneRpcFailure(-32602, "afterSeq must be a nonnegative safe integer.");
        result = await model.call("session.events", p); break;
      }
      case "session.readToolImage": {
        const p = session(request.params, ["imageId"]);
        if (!identifier(p.imageId)) throw new PhoneRpcFailure(-32602, "Invalid imageId.");
        result = await model.call("session.readToolImage", p); break;
      }
      case "session.readToolOutput": {
        const p = params(request.params, ["sessionId", "toolCallId", "offset"], ["sessionId", "toolCallId"]);
        if (!identifier(p.sessionId) || !identifier(p.toolCallId) || (p.offset !== undefined && !integer(p.offset))) {
          throw new PhoneRpcFailure(-32602, "Invalid recorded-tool parameters.");
        }
        result = await model.call("session.readToolOutput", { ...p, offset: p.offset ?? 0 }); break;
      }
      case "task.list": {
        const p = params(request.params, ["sessionId"], []);
        if (p.sessionId !== undefined && !identifier(p.sessionId)) throw new PhoneRpcFailure(-32602, "Invalid sessionId.");
        result = await model.tasks(p.sessionId as string | undefined); break;
      }
      case "task.read": {
        const p = session(request.params, ["taskId"]);
        if (typeof p.taskId !== "string" || !p.taskId || Buffer.byteLength(p.taskId) > 1024 || /[\p{Cc}\p{Cs}]/u.test(p.taskId)) {
          throw new PhoneRpcFailure(-32602, "Invalid taskId.");
        }
        result = await model.call("task.read", p); break;
      }
      // A conversation's subagents and each one's own conversation, read-only
      // as on the desktop (SubagentsPanel); stopping or telling one is a task operation.
      case "session.subagents.list": { const p = session(request.params); result = await model.call("session.subagents.list", p); break; }
      case "session.subagents.read": {
        const p = session(request.params, ["subagentId"]);
        if (typeof p.subagentId !== "string" || !p.subagentId || Buffer.byteLength(p.subagentId) > 256 || /[\p{Cc}\p{Cs}]/u.test(p.subagentId)) {
          throw new PhoneRpcFailure(-32602, "Invalid subagentId.");
        }
        result = await model.call("session.subagents.read", p); break;
      }
      // What a conversation was started with and keeps: its appended system
      // prompt and its tool limits, read back beside its title as the
      // desktop does (`launchOptions.ts`). The person's own words, read-only.
      case "session.launchOptions": { const p = session(request.params); result = await model.call("session.launchOptions", p); break; }
      // A conversation's allowance as its Agent last reported it, or asked
      // again (`refresh`, no model turn): the desktop's context control's
      // reading, its Agent's account's for one not running (`readModel.quota`).
      case "session.quota": {
        const p = params(request.params, ["sessionId", "refresh"], ["sessionId"]);
        if (!identifier(p.sessionId) || (p.refresh !== undefined && typeof p.refresh !== "boolean")) throw new PhoneRpcFailure(-32602, "Invalid allowance parameters.");
        result = await model.quota(p.sessionId as string, p.refresh === true); break;
      }
      // One collaboration run, whole but for its patches (`runs.ts`); the list is in the phone's state.
      case "run.read": {
        const p = params(request.params, ["runId"]);
        if (!identifier(p.runId)) throw new PhoneRpcFailure(-32602, "Invalid runId.");
        result = await model.run(p.runId); break;
      }
      default: throw new PhoneRpcFailure(-32601, "Method is not available on the phone.");
    }
    return rpcResult(request.id, result);
  } catch (error) {
    if (error instanceof PhoneError) throw error;
    return rpcError(request.id, error);
  }
}
