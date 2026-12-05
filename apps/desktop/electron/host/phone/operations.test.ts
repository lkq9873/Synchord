import { randomUUID } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { CommandLedger } from "./ledger";
import { rpcResult } from "./rpc";
import { WorkflowBridge } from "./workflows";
import { gatewayFixture, http, rpc, approval, input } from "./testOperations";
import { SEQUENTIAL_RUN_STATUSES, SEQUENTIAL_STEP_STATUSES } from "../../../src/sequentialWorkflow";

const closers: Array<() => Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0)) await close(); });
const fixture = async () => { const f = await gatewayFixture(); closers.push(f.close); return f; };
describe("phone operations", () => {
  it("exposes only operation literals and validates narrow text/identity parameters before forwarding", async () => {
    const f = await fixture(); expect((await http(f, "bootstrap")).json.features).toEqual(["pairing", "sessions", "runs", "quota", "operations", "workflows", "manage", "accounts"]);
    for (const [method, p] of [["turn.start", { sessionId: "session", prompt: "text", model: "injected" }], ["turn.start", { sessionId: "session", prompt: " " }], ["turn.start", { sessionId: "session", prompt: "x".repeat(32769) }], ["turn.steer", { sessionId: "session", turnId: "turn", prompt: "text", attachments: [] }], ["turn.cancel", { sessionId: "session", turnId: "" }], ["task.stop", { sessionId: "session", taskId: "x".repeat(1025) }]]) {
      expect((await rpc(f, method as string, p)).json.error.code).toBe(-32602);
    }
    for (const method of ["session.open", "git.commit", "settings.update", "browser.execute"]) expect((await rpc(f, method, {})).json.error.code).toBe(-32601);
    // Operations the phone has, refused before anything is forwarded when their parameters are not theirs.
    for (const [method, p] of [["session.create", {}], ["session.create", { workspacePath: "/p", agent: "codex", transport: "acp" }], ["session.configure", { sessionId: "session", configId: "model" }],
      // A conversation's own changes: one at a time, a name of words, nothing else.
      ["session.update", { sessionId: "session" }], ["session.update", { sessionId: "session", title: "A", favorite: true }], ["session.update", { sessionId: "session", title: " " }],
      ["session.update", { sessionId: "session", title: "a\nb" }], ["session.update", { sessionId: "session", archived: "yes" }], ["session.update", { sessionId: "session", workspacePath: "/elsewhere" }],
      ["session.delete", { sessionId: "session", force: true }], ["session.delete", {}]]) {
      expect((await rpc(f, method as string, p)).json.error.code).toBe(-32602);
    }
    expect(f.service.sent.some((frame) => ["session.open", "session.create", "session.setConfigOption", "session.update", "session.delete", "turn.start", "turn.steer", "turn.cancel", "task.stop", "task.message"].includes(frame.method))).toBe(false);
  });
  it("resumes the same dormant session with replacement forbidden, then sends a text-only turn", async () => {
    const f = await fixture(); f.service.sessions[0].live = false;
    expect((await rpc(f, "turn.start", { sessionId: "session", prompt: "Continue" })).json.result).toEqual({ turnId: "turn" });
    expect(f.service.sent.find((frame) => frame.method === "session.open").params).toEqual({ sessionId: "session", allowReplacement: false });
    expect(f.service.sent.find((frame) => frame.method === "turn.start").params).toEqual({ sessionId: "session", prompt: "Continue", attachments: [] });
  });
  it("checks the exact live turn and steering capability, and stops only observed owned tasks", async () => {
    const f = await fixture(); Object.assign(f.service.sessions[0], { runtime: "running", activeTurnId: "turn", acceptsTurnSteering: false });
    expect((await rpc(f, "turn.steer", { sessionId: "session", turnId: "turn", prompt: "Change" })).json.error.code).toBe(-32041);
    f.service.sessions[0].acceptsTurnSteering = true;
    expect((await rpc(f, "turn.steer", { sessionId: "session", turnId: "other", prompt: "Change" })).json.error.code).toBe(-32041);
    expect((await rpc(f, "turn.steer", { sessionId: "session", turnId: "turn", prompt: "Change" })).json.result).toEqual({ accepted: true });
    expect((await rpc(f, "turn.cancel", { sessionId: "session", turnId: "turn" })).json.result).toEqual({ cancelled: true });
    expect((await rpc(f, "task.stop", { sessionId: "session", taskId: "task" })).json.error.code).toBe(-32041);
    f.service.sessions[0].tasks = { observing: true, items: [], liveBackground: [{ id: "task", description: "Owned", ambient: false }] };
    expect((await rpc(f, "task.stop", { sessionId: "session", taskId: "other" })).json.error.code).toBe(-32041);
    expect((await rpc(f, "task.stop", { sessionId: "session", taskId: "task" })).json.result).toEqual({ accepted: true });
  });
  it("messages observed owned subagents at work, completed and stopped, without substituting a turn or session", async () => {
    const f = await fixture();
    for (const status of ["inProgress", "waitingApproval", "completed", "stopped"]) {
      f.service.sessions[0].tasks = { observing: true, liveBackground: status === "inProgress" ? [{ id: "child", description: "Worker", ambient: false }] : [],
        items: [{ id: "child", description: "Worker", kind: "subagent", ambient: false, status, acceptsMessages: true }] };
      expect((await rpc(f, "task.message", { sessionId: "session", taskId: "child", prompt: `Next: ${status}` })).json.result).toEqual({ accepted: true });
    }
    expect(f.service.sent.filter((frame) => frame.method === "task.message").map((frame) => frame.params)).toEqual(
      ["inProgress", "waitingApproval", "completed", "stopped"].map((status) => ({ sessionId: "session", taskId: "child", prompt: `Next: ${status}` })),
    );
    expect(f.service.sent.some((frame) => ["session.open", "session.create", "turn.start"].includes(frame.method))).toBe(false);
  });
  it("rejects invalid task words, unsupported tasks and lost observation before forwarding", async () => {
    const f = await fixture();
    const tasks = { observing: true, liveBackground: [], items: [{ id: "child", description: "Worker", ambient: false, acceptsMessages: true }] };
    f.service.sessions[0].tasks = tasks;
    const p = { sessionId: "session", taskId: "child", prompt: "Continue" };
    for (const invalid of [{ ...p, prompt: " " }, { ...p, prompt: "x".repeat(32769) }, { ...p, prompt: "\u0000" },
      { ...p, taskId: "child\n" }, { ...p, model: "injected" }, { sessionId: "session", taskId: "child" }]) {
      expect((await rpc(f, "task.message", invalid)).json.error.code).toBe(-32602);
    }
    expect((await rpc(f, "task.message", { ...p, taskId: "other-session-task" })).json.error.code).toBe(-32041);
    tasks.items[0].acceptsMessages = false;
    expect((await rpc(f, "task.message", p)).json.error.code).toBe(-32041);
    tasks.items[0].acceptsMessages = true; tasks.observing = false;
    expect((await rpc(f, "task.message", p)).json.error.code).toBe(-32041);
    tasks.observing = true; f.service.sessions[0].live = false;
    expect((await rpc(f, "task.message", p)).json.error.code).toBe(-32041);
    expect(f.service.sent.some((frame) => ["task.message", "session.open"].includes(frame.method))).toBe(false);
  });
  it("deduplicates task-message retries and persists neither words nor extra vendor acknowledgement fields", async () => {
    const f = await fixture(), id = randomUUID();
    f.service.sessions[0].tasks = { observing: true, liveBackground: [], items: [{ id: "child", description: "Worker", ambient: false, acceptsMessages: true }] };
    f.service.override((method) => method === "task.message" ? { accepted: false, private: "Vendor private reply" } : undefined);
    const p = { sessionId: "session", taskId: "child", prompt: "Private instruction" };
    const first = await rpc(f, "task.message", p, id);
    expect(first.json.result).toEqual({ accepted: false });
    expect((await rpc(f, "task.message", p, id)).json).toEqual(first.json);
    expect((await rpc(f, "task.message", { ...p, prompt: "Changed" }, id)).json.error.code).toBe(-32042);
    expect(f.service.sent.filter((frame) => frame.method === "task.message")).toHaveLength(1);
    const saved = readFileSync(join(f.root, "phone", "commands.json"), "utf8");
    expect(saved).not.toContain(p.prompt); expect(saved).not.toContain("Vendor private reply");
  });
  it("rechecks device revocation after inspecting a messageable task", async () => {
    const f = await fixture(); let finish!: (value: unknown) => void;
    f.service.sessions[0].tasks = { observing: true, liveBackground: [], items: [{ id: "child", description: "Worker", ambient: false, acceptsMessages: true }] };
    f.service.override((method) => method === "session.inspect" ? new Promise((resolve) => { finish = resolve; }) : undefined);
    const pending = rpc(f, "task.message", { sessionId: "session", taskId: "child", prompt: "Never send" });
    await expect.poll(() => !!finish).toBe(true);
    await f.gateway.revokeDevice(f.device.id); finish({ session: f.service.sessions[0], snapshot: f.service.snapshot() });
    expect((await pending).status).toBe(401);
    expect(f.service.sent.some((frame) => frame.method === "task.message")).toBe(false);
  });
  it("does not send a turn when resume reports unavailable or another turn has begun", async () => {
    const f = await fixture(); f.service.sessions[0].live = false;
    f.service.override((method) => method === "session.open" ? { dormant: true, unavailableReason: "private detail" } : undefined);
    expect((await rpc(f, "turn.start", { sessionId: "session", prompt: "Continue" })).json.error.code).toBe(-32041);
    expect(f.service.sent.some((frame) => frame.method === "turn.start")).toBe(false);
  });
  it("shares phone/desktop answer ownership and caches only safe acknowledgement results", async () => {
    const f = await fixture(); f.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval });
    const pending = f.service.bridge.getPendingRequests().requests[0], id = randomUUID();
    const p = { requestId: pending.requestId, response: { optionId: "allow" } };
    expect((await rpc(f, "approval.respond", { ...p, response: { optionId: "invalid" } })).json.error.code).toBe(-32602);
    expect((await rpc(f, "approval.respond", p, id)).json.result).toEqual({ answered: true });
    expect((await rpc(f, "approval.respond", p, id)).json.result).toEqual({ answered: true });
    expect((await rpc(f, "approval.respond", p)).json.error.code).toBe(-32040);
    expect(() => f.service.bridge.respond(71, {})).toThrow("no longer pending");
    f.service.emit({ jsonrpc: "2.0", id: 72, method: "input.request", params: input });
    const question = f.service.bridge.getPendingRequests().requests[0]; f.service.bridge.respond(72, { action: "cancel", values: {} });
    expect((await rpc(f, "input.respond", { requestId: question.requestId, response: { action: "accept", values: {}, clarification: "Words" } })).json.error.code).toBe(-32040);
  });
  it("coalesces concurrent mutation retries, rejects changed content, and never persists the prompt", async () => {
    const f = await fixture(), id = randomUUID(); let finish!: (value: unknown) => void;
    f.service.override((method) => method === "turn.start" ? new Promise((resolve) => { finish = resolve; }) : undefined);
    const first = rpc(f, "turn.start", { sessionId: "session", prompt: "Private prompt" }, id);
    await expect.poll(() => !!finish).toBe(true);
    const second = rpc(f, "turn.start", { prompt: "Private prompt", sessionId: "session" }, id);
    expect((await rpc(f, "turn.start", { sessionId: "session", prompt: "Changed" }, id)).json.error.code).toBe(-32042);
    finish({ turnId: "turn" }); expect((await first).json).toEqual((await second).json);
    expect(f.service.sent.filter((frame) => frame.method === "turn.start")).toHaveLength(1);
    expect(readFileSync(join(f.root, "phone", "commands.json"), "utf8")).not.toContain("Private prompt");
  });
  it("projects only the documented acknowledgement and preserves uncertainty for malformed replies", async () => {
    const f = await fixture(); f.service.override((method) => method === "turn.start" ? { turnId: "turn", private: "Secret" } : undefined);
    expect((await rpc(f, "turn.start", { sessionId: "session", prompt: "Text" })).json.result).toEqual({ turnId: "turn" });
    expect(readFileSync(join(f.root, "phone", "commands.json"), "utf8")).not.toContain("Secret");
    f.service.override((method) => method === "turn.start" ? { unrelated: true } : undefined);
    expect((await rpc(f, "turn.start", { sessionId: "session", prompt: "Text" })).json.error.code).toBe(-32043);
  });
  it("rechecks revocation after inspection before any resume or turn command", async () => {
    const f = await fixture(); let finish!: (value: unknown) => void;
    f.service.override((method) => method === "session.inspect" ? new Promise((resolve) => { finish = resolve; }) : undefined);
    const pending = rpc(f, "turn.start", { sessionId: "session", prompt: "Never send" }); await expect.poll(() => !!finish).toBe(true);
    await f.gateway.revokeDevice(f.device.id); finish({ session: f.service.sessions[0], snapshot: f.service.snapshot() });
    expect((await pending).status).toBe(401); expect(f.service.sent.some((frame) => frame.method === "turn.start")).toBe(false);
  });
  it("publishes workflow revisions, waits for a typed acknowledgement and emits one stop for retries", async () => {
    const f = await fixture(), run = { id: "run", name: "Workflow", status: "running", updatedAtUnixMs: 1, currentStepIndex: 0, steps: [], canStop: true };
    const { workflowRevision } = f.gateway.publishWorkflows({ runs: [run] }) as { workflowRevision: number };
    const id = randomUUID(), params = { runId: "run", workflowRevision };
    expect((await rpc(f, "workflow.stop", { ...params, workflowRevision: 0 })).json.error.code).toBe(-32044);
    const first = rpc(f, "workflow.stop", params, id); await expect.poll(() => f.workflowStops.length).toBe(1);
    const second = rpc(f, "workflow.stop", params, id);
    expect(f.gateway.completeWorkflowStop({ requestId: f.workflowStops[0].requestId, accepted: true })).toEqual({ recorded: true });
    expect((await first).json.result).toEqual({ accepted: true }); expect((await second).json.result).toEqual({ accepted: true });
    expect(f.workflowStops).toHaveLength(1); f.gateway.rendererLost();
    const state = (await rpc(f, "task.list", {})).json.result.workflows;
    expect(state).toMatchObject({ observing: false, runs: [{ id: "run", canStop: false }] });
  });
});
describe("durable command outcomes and workflow uncertainty", () => {
  it("retains an unresolved reservation after restart and expires it only after 24 hours", async () => {
    const root = mkdtempSync(join(tmpdir(), "synchord-ledger-")); closers.push(async () => rmSync(root, { recursive: true, force: true }));
    let now = 1000; const ledger = new CommandLedger(root, () => now), deviceId = randomUUID();
    const request = { jsonrpc: "2.0" as const, id: randomUUID(), method: "turn.start", params: { prompt: "Secret" } };
    const result = await ledger.execute(deviceId, request, async (submitted) => { submitted(); throw new Error("pipe lost"); });
    expect("error" in result && result.error.code).toBe(-32043);
    let calls = 0; const again = new CommandLedger(root, () => now);
    const execute = () => { calls++; return Promise.resolve(rpcResult(request.id, {})); };
    expect(await again.execute(deviceId, request, execute)).toEqual(result); expect(calls).toBe(0);
    now += 86400000; await again.execute(deviceId, request, execute); expect(calls).toBe(1);
  });
  it("refuses ledger capacity and corrupt storage before forwarding", async () => {
    const root = mkdtempSync(join(tmpdir(), "synchord-ledger-")); closers.push(async () => rmSync(root, { recursive: true, force: true }));
    const ledger = new CommandLedger(root), deviceId = randomUUID(); let calls = 0;
    for (let i = 0; i < 128; i++) { const id = randomUUID(); await ledger.execute(deviceId, { jsonrpc: "2.0", id, method: "task.stop", params: {} }, async () => { calls++; return rpcResult(id, { accepted: true }); }); }
    const overflow = await ledger.execute(deviceId, { jsonrpc: "2.0", id: randomUUID(), method: "task.stop", params: {} }, async () => { throw new Error("must not run"); });
    expect("error" in overflow && overflow.error.code).toBe(-32042); expect(calls).toBe(128);
    writeFileSync(join(root, "commands.json"), "corrupt"); const broken = new CommandLedger(root);
    expect(broken.available).toBe(false); expect(() => broken.execute(deviceId, { jsonrpc: "2.0", id: randomUUID(), method: "task.stop", params: {} }, async () => rpcResult("", {}))).toThrow("storage");
    expect(readFileSync(join(root, "commands.json"), "utf8")).toBe("corrupt");
  });
  it("reports uncertain stops after renderer loss, timeout or a failed acknowledgement", async () => {
    const events: any[] = [], workflows = new WorkflowBridge((event) => { events.push(event); return true; }, () => {}, 20);
    const runs = [{ id: "run", name: "Run", status: "running", updatedAtUnixMs: 0, currentStepIndex: 0, steps: [], canStop: true }];
    for (const mode of ["lost", "timeout", "failed"]) {
      const { workflowRevision } = workflows.publish({ runs });
      const pending = workflows.stop("run", workflowRevision, () => {}), check = expect(pending).rejects.toMatchObject({ code: -32043 });
      if (mode === "lost") workflows.lost();
      if (mode === "failed") workflows.complete({ requestId: events.at(-1).requestId, accepted: false, error: "private error" });
      await check;
      expect(workflows.complete({ requestId: events.at(-1).requestId, accepted: true })).toEqual({ recorded: false });
    }
  });
  it("validates workflow summaries and stays aligned with the existing status enums", () => {
    const workflows = new WorkflowBridge(() => true, () => {});
    for (const status of SEQUENTIAL_RUN_STATUSES) workflows.publish({ runs: [{ id: "run", name: "Run", status, updatedAtUnixMs: 0, currentStepIndex: 0, steps: [], canStop: false }] });
    for (const status of SEQUENTIAL_STEP_STATUSES) workflows.publish({ runs: [{ id: "run", name: "Run", status: "running", updatedAtUnixMs: 0, currentStepIndex: 0, steps: [{ id: "step", sessionId: "session", role: "review", status }], canStop: true }] });
    expect(() => workflows.publish({ runs: [{ id: "run", prompt: "Secret" }] })).toThrow();
  });
});
