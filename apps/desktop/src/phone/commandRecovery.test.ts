import { describe, expect, it, vi } from "vitest";
import { readPhoneCommand } from "../../../../packages/phone-client/commandRecovery";
import { PhoneCommandFactory, type PhoneActionObservation, type PhoneCommandCheckpoint } from "../../../../packages/phone-client/operations";
import { RPC_ERRORS } from "../../../../packages/phone-client/gateway";
import { PHONE_COMMAND_RETENTION_MS } from "../phoneContract";

const saved = (method: PhoneCommandCheckpoint["method"], params: Record<string, unknown>): PhoneCommandCheckpoint => ({ version: 1, method, id: "original", encodedParams: JSON.stringify(params), owner: { bootId: "boot", connectionId: "service" }, firstSentAt: 1000, unknown: false });
const cases: Array<[PhoneCommandCheckpoint["method"], Record<string, unknown>]> = [
  ["approval.respond", { requestId: "broker", response: { optionId: "feedback", feedback: "Own words 日本語" } }],
  ["input.respond", { requestId: "broker", response: { action: "accept", values: { choices: ["a", "b"], number: 0, enabled: false } } }],
  ["input.respond", { requestId: "broker", response: { action: "accept", values: {}, clarification: "Own words" } }],
  ["task.message", { sessionId: "session", taskId: "child", prompt: "Continue briefly" }],
  ["task.stop", { sessionId: "session", taskId: "child" }],
  ["turn.cancel", { sessionId: "session", turnId: "old-turn" }],
  ["workflow.stop", { runId: "run", workflowRevision: 7 }],
  ["session.create", { workspacePath: "/project", agent: "claude", model: "legacy-opus", permissionMode: "bypassPermissions", acknowledged: true }],
  ["session.configure", { sessionId: "session", configId: "model", value: "legacy-opus" }],
];
function fixture(now = 1200) {
  const observation: PhoneActionObservation = { foreground: true, socketOpen: true, socketGeneration: 2, stateGeneration: 2, bootstrapGeneration: 2, bootstrap: { bootId: "boot", features: ["operations"] },
    state: { revision: 2, service: { connected: true, connectionId: "service" }, catalog: null, pending: [], tasks: null, workflows: { observing: false, revision: 99, runs: [] } } };
  const rpc = vi.fn(async (_method: string, _params: Record<string, unknown>, _id?: string): Promise<unknown> => ({ answered: true, cancelled: true, accepted: true, sessionId: "created", configId: "model", value: "legacy-opus" }));
  const newId = vi.fn(() => "replacement"), factory = new PhoneCommandFactory({ rpc: async <T,>(method: string, params: Record<string, unknown>, id?: string): Promise<T> => await rpc(method, params, id) as T }, () => observation, newId, () => now);
  return { observation, rpc, newId, factory };
}
describe("restored phone command allowlist and identity", () => {
  it.each(cases)("reconstructs %s without allocating or sending, then retries the original payload after its live target vanished", async (method, params) => {
    const f = fixture(), record = saved(method, params), command = f.factory.restore(record);
    record.id = "edited"; record.owner.connectionId = "edited"; expect(f.newId).not.toHaveBeenCalled(); expect(f.rpc).not.toHaveBeenCalled();
    await command.run(); expect(f.rpc).toHaveBeenCalledExactlyOnceWith(method, params, "original");
  });
  it("refuses unsent records, extra credentials/transport fields, arbitrary methods and changed encodings", () => {
    const f = fixture(), original = saved("session.create", { workspacePath: "/project", agent: "claude" });
    for (const changed of [{ ...original, method: "agent.login" }, { ...original, firstSentAt: undefined }, { ...original, owner: { ...original.owner, token: "fixture" } },
      { ...original, encodedParams: JSON.stringify({ workspacePath: "/project", agent: "claude", transport: "acp" }) }, { ...original, encodedParams: " " + original.encodedParams }]) expect(() => readPhoneCommand(changed)).toThrow();
    expect(f.rpc).not.toHaveBeenCalled();
  });
  it.each([
    ["input.respond", { requestId: "broker", response: { action: ["accept"], values: {} } }],
    ["input.respond", { requestId: "broker", response: { action: "decline", values: { choice: "a" } } }],
    ["input.respond", { requestId: "broker", response: { action: "accept", values: { injected: { nested: true } } } }],
    ["approval.respond", { requestId: "broker", response: { optionId: "allow", token: "fixture" } }],
    ["session.create", { workspacePath: "/project", agent: ["claude"] }],
    ["session.configure", { sessionId: "session", configId: "permission_mode", value: "bypass" }],
    ["workflow.stop", { runId: "run", workflowRevision: -1 }],
  ] as Array<[PhoneCommandCheckpoint["method"], Record<string, unknown>]>)("rejects invalid saved %s parameters", (method, params) => {
    expect(() => readPhoneCommand(saved(method, params))).toThrow();
  });
  it("keeps ownership/retention checks and unknown outcomes after reconstruction", async () => {
    const f = fixture(), record = saved("task.stop", { sessionId: "session", taskId: "child" }), command = f.factory.restore(record);
    f.observation.state!.service.connectionId = "replacement"; await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown }); expect(command.status).toBe("unknown");
    const rollback = f.factory.restore({ ...record, firstSentAt: 1300 }); await expect(rollback.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    const old = fixture(1000 + PHONE_COMMAND_RETENTION_MS), expired = old.factory.restore(record); await expect(expired.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(f.rpc).not.toHaveBeenCalled(); expect(old.rpc).not.toHaveBeenCalled();
  });
});
