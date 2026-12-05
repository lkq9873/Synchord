import { afterEach, describe, expect, it, vi } from "vitest";
import { PhoneActions, PhoneCommandFactory, type PhoneActionObservation, type PhoneCommand } from "../../../packages/phone-client/operations";
import { PHONE_COMMAND_RETENTION_MS, type PhoneState } from "../../desktop/src/phoneContract";
import { ComposerJournal, readComposerRecord, type ComposerRecord } from "../src/client/composerJournal";
import { describeControl, readControl } from "../src/client/controlRecovery";

const owner = { origin: "https://fixture.tailnet.ts.net", serverId: "desktop", deviceId: "phone" };
const bindings: Array<{ cancelPending(): void }> = [];
afterEach(() => { for (const binding of bindings.splice(0)) binding.cancelPending(); vi.useRealTimers(); });
function fixture(initial?: unknown) {
  let saved = structuredClone(initial), now = 1000, ids = 0;
  const io = { load: vi.fn(async () => structuredClone(saved)), save: vi.fn(async (record: ComposerRecord) => { saved = structuredClone(record); }), clear: vi.fn(async () => { saved = undefined; }) };
  const state: PhoneState = { revision: 1, service: { connected: true, connectionId: "service" },
    pending: [{ kind: "approval", requestId: "broker", request: { sessionId: "session", turnId: "turn", approvalId: "raw", title: "Read the fixture?", options: [{ optionId: "feedback", label: "Send feedback", kind: "reject_once" }] } },
      { kind: "input", requestId: "question", request: { sessionId: "session", inputId: "raw", title: "Which fixture?", fields: [] } }],
    tasks: [{ sessionId: "session", tasks: { observing: true, liveBackground: [{ id: "child" }], items: [{ id: "child", description: "Original child", ambient: false, acceptsMessages: true }] } }],
    workflows: { revision: 7, observing: true, runs: [{ id: "run", name: "Original workflow", status: "running", currentStepIndex: 0, steps: [], updatedAtUnixMs: 0, canStop: true }] },
    catalog: { projects: [], sessions: [{ sessionId: "session", title: "Original chat", workspaceRoot: "project", workspacePath: "/project", agent: "antigravity", agentVersion: "fixture", transport: "antigravity_server", favorite: false, archived: false, createdAtUnixMs: 0, updatedAtUnixMs: 0, runtime: "running", live: true, activeTurnId: "turn", pending: { approvals: 1, inputs: 1 }, actions: { start: { available: false }, steer: { available: true }, cancel: { available: true } } }] } };
  const observation: PhoneActionObservation = { foreground: true, socketOpen: true, socketGeneration: 1, stateGeneration: 1, bootstrapGeneration: 1, bootstrap: { bootId: "boot", features: ["operations", "workflows"] }, state };
  const rpc = vi.fn(async (method: string, params: Record<string, unknown>, _id?: string): Promise<unknown> => method === "approval.respond" || method === "input.respond" ? { answered: true }
    : method === "turn.cancel" ? { cancelled: true } : method === "session.create" ? { sessionId: "created" } : method === "session.configure" ? { configId: params.configId, value: params.value } : { accepted: true });
  const gateway = { rpc: async <T,>(method: string, params: Record<string, unknown>, id?: string) => await rpc(method, params, id) as T };
  const actions = new PhoneActions(gateway, () => observation, () => `id-${++ids}`, () => now), factory = new PhoneCommandFactory(gateway, () => observation, () => `id-${++ids}`, () => now);
  const journal = new ComposerJournal(io);
  const bind = (next = journal, expected = owner) => { const b = next.binding(expected, (record) => actions.restoreCommand(record), (key, record) => describeControl(key, record, state)); bindings.push(b); return b; };
  const prepare = (method: "session.create" | "session.configure", params: Record<string, unknown>) => factory.prepare(method, params, factory.ready(), () => {});
  return { io, actions, rpc, state, observation, journal, bind, prepare, saved: () => saved as ComposerRecord, time(value: number) { now = value; } };
}
type Fixture = ReturnType<typeof fixture>;
const cases: Array<{ key: string; draft?: unknown; prepare(f: Fixture): PhoneCommand<unknown>; remove(f: Fixture): void }> = [
  { key: "approval:broker", draft: "Please use the owned fixture", prepare: (f) => f.actions.prepareApproval("broker", { optionId: "feedback", feedback: "Please use the owned fixture" }), remove: (f) => { f.state.pending = []; } },
  { key: "input:question", draft: { values: { words: "日本語", count: 3, enabled: false, choices: ["a", "b"] }, clarification: "" }, prepare: (f) => f.actions.prepareInput("question", { action: "accept", values: { words: "日本語", count: 3, enabled: false, choices: ["a", "b"] } }), remove: (f) => { f.state.pending = []; } },
  { key: "task.message:session:child", draft: "Continue the fixture briefly", prepare: (f) => f.actions.prepareTaskMessage("session", "child", "Continue the fixture briefly"), remove: (f) => { f.state.tasks = []; } },
  { key: "task.stop:session:child", prepare: (f) => f.actions.prepareTaskStop("session", "child"), remove: (f) => { f.state.tasks = []; } },
  { key: "workflow.stop:run", prepare: (f) => f.actions.prepareWorkflowStop("run", 7), remove: (f) => { f.state.workflows.runs = []; f.state.workflows.revision++; } },
  { key: "cancel:session:turn", prepare: (f) => f.actions.prepareCancel("session", "turn"), remove: (f) => { f.state.catalog!.sessions[0].activeTurnId = "replacement"; } },
  { key: "session.create", draft: { workspacePath: "/project", agent: "claude", model: "legacy", permissionMode: "bypass", acknowledged: true }, prepare: (f) => f.prepare("session.create", { workspacePath: "/project", agent: "claude", model: "legacy", permissionMode: "bypass", acknowledged: true }), remove: (f) => { f.state.catalog!.projects = []; } },
  { key: "config:session:model", prepare: (f) => f.prepare("session.configure", { sessionId: "session", configId: "model", value: "legacy" }), remove: (f) => { f.state.catalog!.sessions = []; } },
];

describe("durable native forms and original operation ids", () => {
  it.each(cases)("restores $key after a lost reply and retrieves only the original intent after its target changes", async (test) => {
    const f = fixture(), b = f.bind(); expect(b.forms.locked(test.key)).toBe(true); await b.initialize();
    if (test.draft !== undefined) b.forms.edit(test.key, test.draft);
    f.rpc.mockRejectedValueOnce(new TypeError("Reply lost")); await expect(b.forms.submit(test.key, () => test.prepare(f))).rejects.toThrow("Reply lost");
    const record = structuredClone(f.saved()), intent = record.controls![0].intent!; expect(intent).toMatchObject({ id: "id-1", owner: { bootId: "boot", connectionId: "service" }, firstSentAt: 1000 });
    test.remove(f); const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize();
    expect(cold.forms.locked(test.key)).toBe(true); expect(() => cold.forms.edit(test.key, "replacement")).toThrow(); expect(f.rpc).toHaveBeenCalledTimes(1);
    await cold.forms.retry(test.key); expect(f.rpc.mock.calls).toEqual([0, 1].map(() => [intent.method, JSON.parse(intent.encodedParams), intent.id])); expect(f.saved().controls).toEqual([]);
  });
  it("upgrades composer v1 in place while preserving drafts and adding independent form drafts without sending", async () => {
    const original = { version: 1, owner, entries: [{ sessionId: "session", draft: { prompt: "0.6 draft", photos: [] } }] };
    const f = fixture(original), b = f.bind(); await b.initialize(); b.forms.edit("approval:broker", "Feedback draft"); b.forms.edit("input:question", { values: { enabled: false, count: 0 }, clarification: "" });
    b.forms.edit("task.message:session:child", "Task draft"); b.forms.edit("session.create", { workspacePath: "/project", agent: "" }); await b.flush();
    expect(f.saved()).toMatchObject({ version: 3, entries: original.entries }); expect(f.saved().controls).toHaveLength(4);
    const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); expect(cold.forms.draft("input:question", null)).toEqual({ values: { enabled: false, count: 0 }, clarification: "" });
    expect(cold.forms.draft("task.message:session:child", "")).toBe("Task draft"); expect(cold.context("approval:broker")).toEqual({ title: "Read the fixture?", sessionId: "session" }); expect(f.rpc).not.toHaveBeenCalled();
  });
  it("awaits the immutable approval record before dispatch and blocks an unsaved decision on disk failure", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit("approval:broker", "Feedback draft"); f.io.save.mockRejectedValue(new Error("Disk full"));
    await expect(b.forms.submit("approval:broker", () => f.actions.prepareApproval("broker", { optionId: "feedback", feedback: "Original words" }))).rejects.toThrow(/storage/); expect(f.rpc).not.toHaveBeenCalled();
    f.io.save.mockImplementation(async (record) => { const r = record.controls![0]; expect(r.intent?.id).toBe("id-1"); expect(JSON.parse(r.intent!.encodedParams).response.feedback).toBe("Original words"); });
    await b.forms.retry("approval:broker"); expect(f.rpc.mock.calls[0][2]).toBe("id-1");
  });
  it.each(["boot", "service", "expired", "rollback"])("keeps a recovered decision unknown after %s and requires a checked new decision", async (change) => {
    const f = fixture(), b = f.bind(); await b.initialize(); f.rpc.mockRejectedValueOnce(new TypeError("Reply lost")); await expect(b.forms.submit("approval:broker", () => cases[0].prepare(f))).rejects.toThrow();
    if (change === "boot") f.observation.bootstrap!.bootId = "replacement"; else if (change === "service") f.state.service.connectionId = "replacement"; else f.time(change === "expired" ? 1000 + PHONE_COMMAND_RETENTION_MS : 999);
    const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); await expect(cold.forms.retry("approval:broker")).rejects.toThrow(/unknown/);
    expect(f.rpc).toHaveBeenCalledTimes(1); expect(() => cold.forms.reset("approval:broker")).toThrow(/Check/); cold.forms.reset("approval:broker", true); await cold.flush(); expect(f.saved().controls).toEqual([]);
  });
  it("does not turn failed acknowledgement cleanup into a fresh creation under a new id", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); f.rpc.mockImplementationOnce(async () => { f.io.save.mockRejectedValue(new Error("Cleanup failed")); return { sessionId: "created" }; });
    await expect(b.forms.submit("session.create", () => cases[6].prepare(f))).resolves.toEqual({ sessionId: "created" });
    const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); expect(cold.forms.locked("session.create")).toBe(true); expect(cold.forms.state("session.create")?.command?.id).toBe("id-1"); expect(f.rpc).toHaveBeenCalledTimes(1);
  });
  it("keeps declined task-message words but never persists a confirmed stop or rejected RPC as an unconfirmed intent", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit(cases[2].key, cases[2].draft); f.rpc.mockResolvedValueOnce({ accepted: false }); await b.forms.submit(cases[2].key, () => cases[2].prepare(f));
    expect(f.saved().controls).toEqual([{ key: cases[2].key, draft: cases[2].draft, context: { sessionId: "session", title: "Original child" } }]);
    const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); expect(cold.forms.state(cases[2].key)).toBeUndefined(); expect(cold.forms.locked(cases[2].key)).toBe(false);
    await cold.forms.submit(cases[3].key, () => cases[3].prepare(f)); expect(f.saved().controls).toHaveLength(1);
  });
  it("rejects duplicate/cross-form ids, wrong contexts, additional methods/secrets and nonfinite/nested input drafts before any hydration", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); f.rpc.mockRejectedValueOnce(new TypeError("Reply lost")); await expect(b.forms.submit(cases[0].key, () => cases[0].prepare(f))).rejects.toThrow();
    const record = f.saved(), c = record.controls![0];
    for (const control of [{ ...c, key: "approval:other" }, { ...c, intent: { ...c.intent, method: "git.commit" } }, { ...c, draft: { token: "fixture" } }, { ...c, context: { title: "Title", token: "fixture" } }]) expect(() => readControl(control)).toThrow();
    for (const controls of [[c, c], Array.from({ length: 101 }, (_, n) => ({ key: `approval:${n}`, draft: "Words" }))]) expect(() => readComposerRecord({ ...record, controls })).toThrow();
    for (const values of [{ x: NaN }, { x: Infinity }, { x: { injected: true } }]) expect(() => readControl({ key: "input:question", draft: { values, clarification: "" } })).toThrow();
    const repeated = { ...c.intent, method: "turn.start", encodedParams: JSON.stringify({ sessionId: "session", prompt: "Original" }) };
    expect(() => readComposerRecord({ ...record, entries: [{ sessionId: "session", draft: { prompt: "Original", photos: [] }, intent: repeated }] })).toThrow();
    const setting = { ...cases[7].prepare(f).checkpoint(), firstSentAt: 1000 };
    expect(() => readControl({ key: cases[7].key, intent: setting, context: { sessionId: "wrong" } })).toThrow();
    const bad = f.bind(new ComposerJournal({ ...f.io, load: async () => ({ ...record, controls: [{ ...c, key: "input:other" }] }) })); await bad.initialize(); expect(bad.snapshot().loaded).toBe(false); expect(bad.forms.rows()).toEqual([]);
  });
  it("forgetting/erasing includes every form and prevents a late task acknowledgement from reviving it", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit(cases[2].key, cases[2].draft); let respond!: (value: unknown) => void;
    f.rpc.mockImplementationOnce(() => new Promise((resolve) => { respond = resolve; })); const send = b.forms.submit(cases[2].key, () => cases[2].prepare(f)); await vi.waitFor(() => expect(f.rpc).toHaveBeenCalledTimes(1));
    await expect(b.erase()).rejects.toThrow(); await f.journal.forget(); respond({ accepted: true }); await send; expect(f.saved()).toBeUndefined(); expect(b.forms.locked(cases[2].key)).toBe(true);
    const fresh = f.bind(); await fresh.initialize(); fresh.forms.edit("input:question", { values: {}, clarification: "Draft" }); await fresh.flush(); await fresh.erase(); expect(fresh.forms.rows()).toEqual([]); expect(f.saved()).toBeUndefined();
  });
});
