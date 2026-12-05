import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { validateDecision } from "./decisionValidation";
import { DecisionBroker } from "./broker";
import { approval, input, serviceFixture } from "./testOperations";
import type { UserInputRequest } from "../../../src/generated/UserInputRequest";

const closers: Array<() => Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0)) await close(); });
const service = async () => { const f = await serviceFixture(); closers.push(f.close); return f; };
describe("shared decision broker", () => {
  it("agrees with the Rust input fixtures", () => {
    const fixture = JSON.parse(readFileSync(fileURLToPath(new URL("../../../../../crates/agentd/tests/fixtures/phone-input-validation.json", import.meta.url)), "utf8"));
    for (const test of fixture.cases) {
      const params: UserInputRequest = { ...input, fields: fixture.fields, clarifies: test.clarifies };
      expect(validateDecision({ method: "input.request", params }, test.response)).toBe(test.valid);
    }
  });
  it("validates offered approval options and feedback without consuming invalid answers", () => {
    const broker = new DecisionBroker("connection"), pending = broker.offer(1, "approval.request", approval);
    for (const invalid of [{ optionId: "unknown" }, { optionId: "allow", feedback: "words" }, { feedback: "words" }, { optionId: "feedback", feedback: "x".repeat(4097) }, { optionId: "allow", extra: true }]) {
      expect(() => broker.claim(1, invalid)).toThrow("answer"); expect(broker.requests.size).toBe(1);
    }
    expect(() => broker.claim("1", {})).toThrow("no longer pending");
    expect(broker.claim(1, { optionId: "feedback", feedback: "Change the plan" }, pending.requestId)).toBe(pending);
    expect(() => broker.claim(1, {})).toThrow("no longer pending");
  });
  it("accepts omission as refusal and rejects unknown question fields and bad clarification", () => {
    const broker = new DecisionBroker("connection"); broker.offer(1, "approval.request", approval); broker.claim(1, {});
    const pending = broker.offer(2, "input.request", input);
    for (const invalid of [{ action: "accept", values: { injected: true } }, { action: "accept", values: {}, clarification: " " }, { action: "cancel", values: {}, clarification: "words" }, { action: "accept", values: {}, extra: true }]) expect(() => broker.claim(2, invalid)).toThrow("answer");
    expect(broker.claim(2, { action: "accept", values: {}, clarification: "More detail" }, pending.requestId)).toBe(pending);
  });
  it.each(["desktop", "phone"])("lets the %s win once, dismisses the other surface, and supports legacy desktop ids", async (winner) => {
    const f = await service(); f.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval });
    const [pending] = f.bridge.getPendingRequests().requests;
    if (winner === "desktop") f.bridge.respond(71, { optionId: "allow" });
    else f.bridge.respondDecision("approval", pending.requestId, { optionId: "allow" }, pending.connectionId);
    expect(() => f.bridge.respondDecision("approval", pending.requestId, {}, pending.connectionId)).toThrow("no longer pending");
    expect(() => f.bridge.respond(71, {})).toThrow("no longer pending");
    expect(f.sent.filter((frame) => frame.id === 71)).toEqual([{ jsonrpc: "2.0", id: 71, result: { optionId: "allow" } }]);
    expect(f.notifications.at(-1)).toMatchObject({ method: "approval.dismiss", params: { approvalId: approval.approvalId, requestId: pending.requestId } });
  });
  it.each(["desktop", "phone"])("lets the %s answer an unbound question before the other", async (winner) => {
    const f = await service(); f.emit({ jsonrpc: "2.0", id: 73, method: "input.request", params: input });
    const pending = f.bridge.getPendingRequests().requests[0], response = { action: "accept", values: {}, clarification: "More detail" };
    if (winner === "desktop") f.bridge.respond(73, response);
    else f.bridge.respondDecision("input", pending.requestId, response, pending.connectionId);
    expect(() => f.bridge.respondDecision("input", pending.requestId, response, pending.connectionId)).toThrow("no longer pending");
    expect(f.sent.filter((frame) => frame.id === 73)).toHaveLength(1);
    expect(f.notifications.at(-1)).toMatchObject({ method: "input.dismiss", params: { requestId: pending.requestId, inputId: input.inputId } });
  });
  it("settles an unavailable write once and a failed desktop dismissal cannot block the answer", async () => {
    const f = await service(); f.bridge.attach({ request: () => true, notification() { throw new Error("gone"); }, exit() {}, stderr() {} });
    f.emit({ jsonrpc: "2.0", id: 74, method: "approval.request", params: approval });
    const pending = f.bridge.getPendingRequests().requests[0]; f.bridge.respondDecision("approval", pending.requestId, {}, pending.connectionId);
    expect(f.sent.find((frame) => frame.id === 74)?.result).toEqual({});
  });
  it("does not consume an invalid desktop answer and replays a stable pending snapshot after attachment", async () => {
    const f = await service(); f.emit({ jsonrpc: "2.0", id: 71, method: "input.request", params: input });
    const before = f.bridge.getPendingRequests();
    expect(() => f.bridge.respond(71, { action: "accept", values: { injected: true } })).toThrow("answer");
    f.bridge.attach({ request: () => true, notification() {}, exit() {}, stderr() {} });
    expect(f.bridge.getPendingRequests()).toEqual(before);
    f.bridge.respond(71, { action: "cancel", values: {} }, before.requests[0].requestId, before.connectionId!);
  });
  it("keeps user decisions across renderer loss when enabled while aborting host work", async () => {
    let signal: AbortSignal | undefined;
    const f = await serviceFixture({ methods: new Set(["browser.execute"]), capabilities: { browserToolsV1: true, windowsToolsV1: false, agentBrowserV1: false }, notification() {},
      request: (_method, _params, current) => { signal = current; return new Promise(() => {}); } }); closers.push(f.close);
    f.bridge.setRetainDecisions(true); f.accept(false);
    f.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval });
    f.emit({ jsonrpc: "2.0", id: 72, method: "browser.execute", params: {} });
    const [pending] = f.bridge.getPendingRequests().requests;
    expect(f.bridge.rendererLost("reload")).toBe(1); expect(signal!.aborted).toBe(true);
    expect(f.bridge.getPendingRequests().requests).toHaveLength(1);
    f.bridge.respondDecision("approval", pending.requestId, {}, pending.connectionId);
    expect(f.sent.find((frame) => frame.id === 71)?.result).toEqual({});
  });
  it("refuses unavailable renderers when disabled and refuses native withdrawals", async () => {
    const f = await service(); f.accept(false);
    f.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval });
    expect(f.bridge.getPendingRequests().requests).toEqual([]); expect(f.sent.find((frame) => frame.id === 71)).toHaveProperty("error");
    f.accept(true); f.emit({ jsonrpc: "2.0", id: 72, method: "input.request", params: input });
    const [pending] = f.bridge.getPendingRequests().requests;
    f.emit({ jsonrpc: "2.0", method: "input.dismiss", params: { inputId: input.inputId } });
    expect(() => f.bridge.respondDecision("input", pending.requestId, { action: "cancel", values: {} }, pending.connectionId)).toThrow("no longer pending");
  });
  it("refuses wrong request/generation keys despite a reused raw RPC id", async () => {
    const first = await service(); first.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval });
    const old = first.bridge.getPendingRequests().requests[0];
    const second = await service(); second.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval });
    expect(() => second.bridge.respond(71, {}, old.requestId, old.connectionId)).toThrow("no longer pending");
    expect(() => second.bridge.respondDecision("approval", old.requestId, {}, old.connectionId)).toThrow("no longer pending");
    expect(second.bridge.pendingReverseCount()).toBe(1);
  });
});
