import type { PhoneRpcRequest, PhoneRpcResponse } from "../../../src/phoneContract";
import type { CreateSessionResponse } from "../../../src/generated/CreateSessionResponse";
import type { InspectSessionResponse } from "../../../src/generated/InspectSessionResponse";
import type { RunResponse } from "../../../src/generated/RunResponse";
import type { PhoneReadModel } from "./readModel";
import { DecisionError } from "./broker";
import { configureChoice, createSessionParams, imageAttachments } from "./conversations";
import { identifier, params, PhoneRpcFailure, rpcResult } from "./rpc";
import type { WorkflowBridge } from "./workflows";

/** A collaboration run's presses, as the desktop's Collaboration tab has them; the service decides what each may do. */
const RUN_METHODS = ["run.stop", "run.judge", "run.resume", "run.retryReview", "run.adopt", "run.discard", "run.speak"] as const;
type RunMethod = typeof RUN_METHODS[number];
const isRunMethod = (method: string): method is RunMethod => (RUN_METHODS as readonly string[]).includes(method);
export const OPERATION_METHODS = new Set<string>(["turn.start", "turn.cancel", "turn.steer", "approval.respond", "input.respond", "task.stop", "task.message", "workflow.stop", "session.create", "session.configure", "session.update", "session.delete",
  ...RUN_METHODS]);
/** What a person may change of a conversation from the phone, one at a time, as on the desktop's list. */
const SESSION_CHANGES = ["title", "favorite", "archived"] as const;
function bad(): never { throw new PhoneRpcFailure(-32602, "Invalid parameters for this phone operation."); }
export function operationParams(rpc: PhoneRpcRequest): void {
  const extra = rpc.method === "turn.start" ? ["prompt", "attachments"] : rpc.method === "turn.steer" ? ["turnId", "prompt"]
    : rpc.method === "turn.cancel" ? ["turnId"] : rpc.method === "task.message" ? ["taskId", "prompt"] : ["taskId"];
  if (rpc.method === "session.create") {
    // Checked against the projects and the Agents when it runs (conversations.ts).
    const p = params(rpc.params, ["workspacePath", "agent", "model", "reasoningEffort", "permissionMode", "acknowledged"], ["workspacePath", "agent"]);
    if (typeof p.workspacePath !== "string" || !p.workspacePath) bad();
  } else if (rpc.method === "session.configure") {
    const p = params(rpc.params, ["sessionId", "configId", "value"]);
    if (!identifier(p.sessionId)) bad();
  } else if (rpc.method === "approval.respond" || rpc.method === "input.respond") {
    const p = params(rpc.params, ["requestId", "response"]);
    if (!identifier(p.requestId) || !p.response || typeof p.response !== "object" || Array.isArray(p.response)) bad();
  } else if (rpc.method === "session.update") {
    const p = params(rpc.params, ["sessionId", ...SESSION_CHANGES], ["sessionId"]);
    if (!identifier(p.sessionId) || SESSION_CHANGES.filter((key) => p[key] !== undefined).length !== 1) bad();
    if (p.title !== undefined && (typeof p.title !== "string" || !p.title.trim() || Buffer.byteLength(p.title) > 1024 || /[\p{Cc}\p{Cs}]/u.test(p.title))) bad();
    if ((p.favorite !== undefined && typeof p.favorite !== "boolean") || (p.archived !== undefined && typeof p.archived !== "boolean")) bad();
  } else if (rpc.method === "session.delete") {
    const p = params(rpc.params, ["sessionId"]);
    if (!identifier(p.sessionId)) bad();
  } else if (isRunMethod(rpc.method)) {
    const fields = rpc.method === "run.stop" ? ["runId", "memberId"] : rpc.method === "run.adopt" ? ["runId", "memberId"]
      : rpc.method === "run.speak" ? ["runId", "memberId", "requestId", "message"] : ["runId"];
    const p = params(rpc.params, fields, rpc.method === "run.stop" ? ["runId"] : rpc.method === "run.speak" ? ["runId", "memberId", "requestId"] : fields);
    if (!identifier(p.runId) || (p.memberId !== undefined && p.memberId !== null && !identifier(p.memberId))) bad();
    if ((rpc.method === "run.adopt" || rpc.method === "run.speak") && !identifier(p.memberId)) bad();
    if (rpc.method === "run.speak" && (!identifier(p.requestId)
      || (p.message !== undefined && p.message !== null && (typeof p.message !== "string" || p.message.length > 16000 || /[\p{Cs}\x00]/u.test(p.message))))) bad();
  } else if (rpc.method === "workflow.stop") {
    const p = params(rpc.params, ["runId", "workflowRevision"]);
    if (!identifier(p.runId) || !Number.isSafeInteger(p.workflowRevision) || Number(p.workflowRevision) < 0) bad();
  } else {
    const p = params(rpc.params, ["sessionId", ...extra], rpc.method === "turn.start" ? ["sessionId", "prompt"] : ["sessionId", ...extra]);
    if (!identifier(p.sessionId) || (p.turnId !== undefined && !identifier(p.turnId))) bad();
    // Words, or images with or without them (as the desktop and agentd take a turn).
    const images = rpc.method === "turn.start" ? imageAttachments(p.attachments) : [];
    if (p.prompt !== undefined && (typeof p.prompt !== "string" || (!p.prompt.trim() && images.length === 0) || Buffer.byteLength(p.prompt) > 32768 || /[\p{Cs}\x00]/u.test(p.prompt))) bad();
    if (p.taskId !== undefined && (typeof p.taskId !== "string" || !p.taskId || Buffer.byteLength(p.taskId) > 1024 || /[\p{Cc}\p{Cs}]/u.test(p.taskId))) bad();
  }
}
/** All awaits before an effect are followed by guard/generation checks. The
 * normal agentd admission gates remain responsible for concurrent desktop work. */
export async function operate(model: PhoneReadModel, workflows: WorkflowBridge, rpc: PhoneRpcRequest,
  guard: () => void, submitted: () => void): Promise<PhoneRpcResponse> {
  const p = rpc.params;
  const generation = model.connection();
  const check = () => { guard(); if (model.connection() !== generation) throw new PhoneRpcFailure(-32041, "Synchord's service changed. Refresh state before submitting an action."); };
  const call = async (method: "session.open" | "session.create" | "session.setConfigOption" | "session.update" | "session.delete" | "turn.start" | "turn.cancel" | "turn.steer" | "task.stop" | "task.message", value: unknown) => {
    check(); submitted(); const reply = await model.operationCall(method, value, generation);
    if (method === "session.open" || method === "session.create" || method === "session.setConfigOption" || method === "session.update" || method === "session.delete") return reply;
    const field = method === "turn.start" ? "turnId" : method === "turn.cancel" ? "cancelled" : "accepted";
    const result = reply && typeof reply === "object" && !Array.isArray(reply) ? (reply as Record<string, unknown>)[field] : undefined;
    if (field === "turnId" ? !identifier(result) : typeof result !== "boolean") throw new Error("Invalid operation acknowledgement");
    return { [field]: result };
  };
  let result: unknown;
  if (rpc.method === "approval.respond" || rpc.method === "input.respond") {
    check();
    submitted();
    try { model.answer(rpc.method === "approval.respond" ? "approval" : "input", p.requestId as string, p.response, generation); }
    catch (error) { if (error instanceof DecisionError) throw new PhoneRpcFailure(error.code, error.message); throw error; }
    result = { answered: true };
  } else if (isRunMethod(rpc.method)) {
    // The service keeps the run's rules and refuses what it does not allow; the answer is the run.
    const value = rpc.method === "run.stop" ? { runId: p.runId, memberId: p.memberId ?? null }
      : rpc.method === "run.adopt" ? { runId: p.runId, memberId: p.memberId }
      : rpc.method === "run.speak" ? { runId: p.runId, memberId: p.memberId, requestId: p.requestId, message: typeof p.message === "string" && p.message.trim() ? p.message : null }
      : { runId: p.runId };
    check(); submitted();
    const reply = await model.operationCall(rpc.method, value, generation) as RunResponse;
    if (!reply?.run || reply.run.runId !== p.runId) throw new Error("Invalid operation acknowledgement");
    model.runChanged(reply.run);
    result = { runId: reply.run.runId, version: reply.run.version, status: reply.run.status };
  } else if (rpc.method === "workflow.stop") {
    check(); result = await workflows.stop(p.runId as string, p.workflowRevision as number, submitted);
  } else if (rpc.method === "session.update" || rpc.method === "session.delete") {
    // The desktop list's own operations: the conversation must be one it lists.
    const catalog = await model.list();
    check();
    if (!catalog.sessions.some((entry) => entry.sessionId === p.sessionId)) throw new PhoneRpcFailure(-32004, "Conversation not found.");
    if (rpc.method === "session.update") {
      // A name given here is the person's, as a rename on the desktop is.
      const change = p.title !== undefined ? { title: (p.title as string).trim() } : p.favorite !== undefined ? { favorite: p.favorite } : { archived: p.archived };
      await call("session.update", { sessionId: p.sessionId, ...change });
      result = { accepted: true };
    } else {
      const reply = await call("session.delete", { sessionId: p.sessionId }) as { deleted?: unknown } | undefined;
      result = { deleted: reply?.deleted === true };
    }
  } else if (rpc.method === "session.create") {
    // The Agents of the side the folder runs on, as the phone was shown them (`agent.list` with the folder).
    const [catalog, agents] = await Promise.all([model.list(), model.agents(p.workspacePath as string)]);
    check();
    const created = await call("session.create", createSessionParams(p, catalog, agents)) as CreateSessionResponse;
    if (!identifier(created?.snapshot?.sessionId)) throw new Error("Invalid operation acknowledgement");
    result = { sessionId: created.snapshot.sessionId };
  } else {
    let view = await model.operationInspect(p.sessionId as string) as InspectSessionResponse;
    check();
    if (rpc.method === "turn.start" || rpc.method === "session.configure") {
      if (view.session.unavailableReason || view.session.activeTurnId || view.session.runtime !== "ready") {
        throw new PhoneRpcFailure(-32041, rpc.method === "turn.start" ? "This conversation is not ready to start a turn. Check its current state on the desktop."
          : "Change this once the conversation is idle.");
      }
      // A setting is the Agent's to apply, as a turn is: one opened from its record starts first.
      if (!view.session.live) {
        const opened = await call("session.open", { sessionId: p.sessionId, allowReplacement: false }) as { dormant?: boolean; unavailableReason?: string };
        if (opened.dormant || opened.unavailableReason) throw new PhoneRpcFailure(-32041, "This conversation could not be resumed. Handle recovery on the desktop.");
        view = await model.operationInspect(p.sessionId as string); check();
        if (!view.session.live || view.session.activeTurnId || view.session.runtime !== "ready") {
          throw new PhoneRpcFailure(-32041, "The conversation changed while resuming. Refresh its state.");
        }
      }
    }
    if (rpc.method === "session.configure") {
      const choice = configureChoice(view, p.configId, p.value);
      await call("session.setConfigOption", { sessionId: p.sessionId, ...choice });
      result = choice;
    } else if (rpc.method === "turn.start") {
      const attachments = imageAttachments(p.attachments);
      if (attachments.length > 0 && !view.snapshot.acceptsImagePrompts) {
        throw new PhoneRpcFailure(-32602, "This conversation's Agent does not take images here.");
      }
      result = await call("turn.start", { sessionId: p.sessionId, prompt: p.prompt, attachments });
    } else if (rpc.method === "turn.cancel" || rpc.method === "turn.steer") {
      if (!view.session.live || view.session.activeTurnId !== p.turnId || (rpc.method === "turn.steer" && !view.session.acceptsTurnSteering)) {
        throw new PhoneRpcFailure(-32041, "This action is not available for the observed turn. Refresh its state.");
      }
      result = rpc.method === "turn.cancel" ? await call("turn.cancel", p) : await call("turn.steer", p);
    } else if (rpc.method === "task.message") {
      const tasks = view.session.tasks;
      // Finished/stopped subagents can run again. Their currently observed
      // capability and ownership matter, rather than membership in liveBackground.
      if (!view.session.live || !tasks?.observing || !tasks.items.some((task) => task.id === p.taskId && task.acceptsMessages)) {
        throw new PhoneRpcFailure(-32041, "This task is not observed as accepting messages. Refresh the task panel.");
      }
      result = await call("task.message", p);
    } else {
      const tasks = view.session.tasks;
      if (!view.session.live || !tasks?.observing || !tasks.liveBackground.some((task) => task.id === p.taskId)) {
        throw new PhoneRpcFailure(-32041, "This task is not observed as live. Refresh the task panel.");
      }
      result = await call("task.stop", p);
    }
  }
  model.refreshAfterOperation();
  return rpcResult(rpc.id, result);
}
