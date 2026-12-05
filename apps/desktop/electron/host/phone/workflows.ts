import { randomUUID } from "node:crypto";
import type { PhoneWorkflowState, PhoneWorkflowStop, PhoneWorkflowSummary } from "../../../src/phoneContract";
import { invalidRequest, objectFields, UUID } from "./policy";
import { identifier, PhoneRpcFailure } from "./rpc";

const runStatuses = ["ready_to_send", "running", "stopped", "completed", "failed", "partial_failed", "recovery_required"];
const stepStatuses = ["pending", "ready_to_send", "running", "succeeded", "failed", "cancelled", "skipped", "partial_failed", "recovery_required"];
const roles = ["implement", "review", "revise"];
const text = (value: unknown, max: number) => typeof value === "string" && Buffer.byteLength(value) <= max && !/[\p{Cc}\p{Cs}]/u.test(value);
type PendingStop = { resolve: (value: { accepted: true }) => void; reject: (error: Error) => void; timer: ReturnType<typeof setTimeout> };

export class WorkflowBridge {
  private value: PhoneWorkflowState = { revision: 0, observing: false, runs: [], unavailableReason: "The desktop has not published its workflows." };
  private readonly pending = new Map<string, PendingStop>();
  constructor(private readonly send: ((event: PhoneWorkflowStop) => boolean) | undefined,
    private readonly changed: () => void, private readonly timeoutMs = 10000) {}
  state(): PhoneWorkflowState { return structuredClone(this.value); }
  publish(body: unknown): { workflowRevision: number } {
    const { runs } = objectFields(body, ["runs"]);
    if (!Array.isArray(runs) || runs.length > 32 || Buffer.byteLength(JSON.stringify(body)) > 65536) invalidRequest();
    const ids = new Set<string>();
    for (const raw of runs) {
      const run = objectFields(raw, ["id", "name", "updatedAtUnixMs", "status", "currentStepIndex", "steps", "canStop", "stopReason"]);
      if (!identifier(run.id) || ids.has(run.id) || !text(run.name, 1024) || !Number.isSafeInteger(run.updatedAtUnixMs)
        || Number(run.updatedAtUnixMs) < 0 || typeof run.status !== "string" || !runStatuses.includes(run.status) || typeof run.canStop !== "boolean"
        || (run.stopReason !== undefined && !text(run.stopReason, 2048)) || !Array.isArray(run.steps) || run.steps.length > 8
        || !Number.isSafeInteger(run.currentStepIndex) || Number(run.currentStepIndex) < 0 || Number(run.currentStepIndex) > run.steps.length
        || (run.canStop && !["ready_to_send", "running"].includes(String(run.status)))) invalidRequest();
      ids.add(run.id);
      const steps = new Set<string>();
      for (const rawStep of run.steps) {
        const step = objectFields(rawStep, ["id", "role", "sessionId", "status", "turnId"]);
        if (!identifier(step.id) || steps.has(step.id) || !identifier(step.sessionId) || typeof step.role !== "string" || !roles.includes(step.role)
          || typeof step.status !== "string" || !stepStatuses.includes(step.status) || (step.turnId !== undefined && !identifier(step.turnId))) invalidRequest();
        steps.add(step.id);
      }
    }
    this.value = { revision: this.value.revision + 1, observing: true, runs: structuredClone(runs) as PhoneWorkflowSummary[] };
    this.changed(); return { workflowRevision: this.value.revision };
  }
  lost(): void {
    this.value = { revision: this.value.revision + 1, observing: false,
      runs: this.value.runs.map((run) => ({ ...run, canStop: false, stopReason: "The desktop workbench is unavailable." })),
      unavailableReason: "The desktop workbench is unavailable." };
    for (const entry of this.pending.values()) { clearTimeout(entry.timer); entry.reject(this.unknown()); }
    this.pending.clear(); this.changed();
  }
  stop(runId: string, revision: number, submitted: () => void): Promise<{ accepted: true }> {
    const run = this.value.runs.find((run) => run.id === runId);
    if (!this.send || !this.value.observing || revision !== this.value.revision || !run?.canStop) {
      throw new PhoneRpcFailure(-32044, "This workflow cannot be stopped from its current observation. Refresh the task panel.");
    }
    if (this.pending.size >= 8) throw new PhoneRpcFailure(-32044, "Too many workflow stops are pending.");
    const requestId = randomUUID();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { this.pending.delete(requestId); reject(this.unknown()); }, this.timeoutMs);
      timer.unref(); this.pending.set(requestId, { resolve, reject, timer });
      submitted();
      if (!this.send!({ requestId, runId, workflowRevision: revision })) {
        clearTimeout(timer); this.pending.delete(requestId); reject(this.unknown());
      }
    });
  }
  complete(body: unknown): { recorded: boolean } {
    const p = objectFields(body, ["requestId", "accepted", "error"]);
    if (typeof p.requestId !== "string" || !UUID.test(p.requestId) || typeof p.accepted !== "boolean"
      || (p.error !== undefined && !text(p.error, 2048))) invalidRequest();
    const entry = this.pending.get(p.requestId); if (!entry) return { recorded: false };
    this.pending.delete(p.requestId); clearTimeout(entry.timer);
    if (p.accepted) entry.resolve({ accepted: true }); else entry.reject(this.unknown());
    return { recorded: true };
  }
  private unknown(): PhoneRpcFailure { return new PhoneRpcFailure(-32043, "The workflow stop outcome is unknown. Refresh state and inspect it on the desktop."); }
}
