import { randomUUID } from "node:crypto";
import type { RpcId } from "../jsonRpc";
import type { PhoneDesktopRequest } from "../../../src/phoneContract";
import type { ApprovalRequest } from "../../../src/generated/ApprovalRequest";
import type { UserInputRequest } from "../../../src/generated/UserInputRequest";
import { validateDecision } from "./decisionValidation";

export class DecisionError extends Error {
  constructor(readonly code: -32040 | -32602, message: string) { super(message); }
}

/** One connection's authoritative decisions, shared by every answer surface. */
export class DecisionBroker {
  readonly requests = new Map<string, PhoneDesktopRequest>();
  constructor(readonly connectionId: string) {}

  offer(id: RpcId, method: "approval.request" | "input.request", params: unknown): PhoneDesktopRequest {
    const entry = { id, method, params, requestId: randomUUID(), connectionId: this.connectionId } as PhoneDesktopRequest;
    this.requests.set(String(id), entry);
    return entry;
  }

  claim(id: RpcId, result: unknown, requestId?: string, connectionId?: string): PhoneDesktopRequest {
    const entry = this.requests.get(String(id));
    if (!entry || entry.id !== id || (requestId !== undefined && entry.requestId !== requestId)
      || (connectionId !== undefined && connectionId !== this.connectionId)) {
      throw new DecisionError(-32040, "This request is no longer pending.");
    }
    if (!validateDecision(entry, result)) throw new DecisionError(-32602, "The answer does not satisfy this request.");
    // No await between checking, validating and claiming. Invalid answers never
    // consume a request, even when a legacy desktop sends only its numeric id.
    this.requests.delete(String(id));
    return entry;
  }

  find(requestId: string, kind: "approval" | "input"): PhoneDesktopRequest {
    const entry = [...this.requests.values()].find((entry) => entry.requestId === requestId && entry.method === `${kind}.request`);
    if (!entry) throw new DecisionError(-32040, "This request is no longer pending.");
    return entry;
  }
}

export function decisionDismiss(entry: PhoneDesktopRequest): { method: string; params: unknown } {
  return { method: entry.method === "approval.request" ? "approval.dismiss" : "input.dismiss",
    params: { requestId: entry.requestId, connectionId: entry.connectionId,
      ...(entry.method === "approval.request" ? { approvalId: (entry.params as ApprovalRequest).approvalId }
        : { inputId: (entry.params as UserInputRequest).inputId }) } };
}
