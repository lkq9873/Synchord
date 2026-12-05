import { afterEach, describe, expect, it, vi } from "vitest";
import { PhoneActions, type PhoneActionObservation } from "../../../packages/phone-client/operations";
import { PHONE_COMMAND_RETENTION_MS, type PhoneState } from "../../desktop/src/phoneContract";
import { ComposerJournal, readComposerRecord, type ComposerRecord } from "../src/client/composerJournal";
import { PickerRecovery } from "../src/client/pickerRecovery";
const owner = { origin: "https://fixture.tailnet.ts.net", serverId: "desktop", deviceId: "phone" };
const photo = { id: "photo", bytes: 8, attachment: { type: "image" as const, name: "photo.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" } };
const draft = { prompt: "Original draft 日本語", photos: [photo] };
const bindings: Array<{ cancelPending(): void }> = [];
afterEach(() => { for (const b of bindings.splice(0)) b.cancelPending(); vi.useRealTimers(); });
function fixture(initial?: unknown) {
  let saved = structuredClone(initial), time = 1000, ids = 0;
  const io = { load: vi.fn(async () => structuredClone(saved)), save: vi.fn(async (record: ComposerRecord) => { saved = structuredClone(record); }), clear: vi.fn(async () => { saved = undefined; }) };
  const state: PhoneState = { revision: 1, service: { connected: true, connectionId: "service" }, pending: [], tasks: [], workflows: { revision: 0, observing: false, runs: [] }, catalog: { projects: [], sessions: [{ sessionId: "session", title: "Original", workspaceRoot: "project", workspacePath: "/project", agent: "antigravity", agentVersion: "fixture", transport: "antigravity_server", favorite: false, archived: false, createdAtUnixMs: 0, updatedAtUnixMs: 0, runtime: "ready", live: true, pending: { approvals: 0, inputs: 0 }, actions: { start: { available: true }, steer: { available: false }, cancel: { available: false } } }] } };
  const observation: PhoneActionObservation = { foreground: true, socketOpen: true, socketGeneration: 1, stateGeneration: 1, bootstrapGeneration: 1, bootstrap: { bootId: "boot", features: ["operations"] }, state };
  const rpc = vi.fn(async (_method: string, _params: Record<string, unknown>, _id?: string): Promise<unknown> => ({ turnId: "turn" }));
  const actions = new PhoneActions({ rpc: async <T,>(method: string, params: Record<string, unknown>, id?: string) => await rpc(method, params, id) as T }, () => observation, () => `id-${++ids}`, () => time);
  const journal = new ComposerJournal(io);
  const bind = (next = journal, expected = owner) => { const b = next.binding(expected, (record) => actions.restoreComposer(record)); bindings.push(b); return b; };
  return { io, rpc, actions, journal, bind, state, observation, saved: () => saved as ComposerRecord | undefined, time: (value: number) => { time = value; } };
}
async function lost(f: ReturnType<typeof fixture>) {
  const b = f.bind(); await b.initialize(); b.forms.edit("send:session", draft);
  f.rpc.mockRejectedValueOnce(new TypeError("Reply lost"));
  await expect(b.forms.submit("send:session", () => f.actions.prepareStart("session", draft.prompt, [photo.attachment]))).rejects.toThrow("Reply lost");
  return b;
}
describe("durable original composer ownership and intent", () => {
  it("does not allow editing/sending until the full journal has been read", async () => {
    const f = fixture(), b = f.bind(); expect(b.forms.locked("send:session")).toBe(true);
    expect(() => b.forms.edit("send:session", draft)).toThrow(); await expect(b.forms.submit("send:session", () => f.actions.prepareStart("session", "new"))).rejects.toThrow();
    await b.initialize(); expect(b.forms.locked("send:session")).toBe(false); expect(f.rpc).not.toHaveBeenCalled();
  });
  it("restores independent text/photo drafts without automatically preparing or dispatching", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit("send:session", draft); b.forms.edit("send:other", { prompt: "Other draft", photos: [] }); await b.flush();
    const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); expect(cold.forms.draft("send:session", null)).toEqual(draft); expect(cold.forms.draft("send:other", null)).toEqual({ prompt: "Other draft", photos: [] });
    expect(cold.forms.state("send:session")).toBeUndefined(); expect(f.rpc).not.toHaveBeenCalled(); expect(JSON.stringify(f.saved())).not.toContain("token");
  });
  it("writes the exact id/body/desktop/service/timestamp before any RPC", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit("send:session", draft);
    f.rpc.mockImplementationOnce(async (method, params, id) => { const intent = f.saved()!.entries[0].intent!; expect(intent).toMatchObject({ id, method, owner: { bootId: "boot", connectionId: "service" }, firstSentAt: 1000 }); expect(JSON.parse(intent.encodedParams)).toEqual(params); return { turnId: "turn" }; });
    await b.forms.submit("send:session", () => f.actions.prepareStart("session", draft.prompt, [photo.attachment])); expect(f.saved()!.entries).toEqual([]);
  });
  it("restarts an unconfirmed request locked and retries only its original id/content after state changes", async () => {
    const f = fixture(); await lost(f); const frozen = f.saved()!.entries[0].intent!;
    const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); expect(cold.forms.locked("send:session")).toBe(true); expect(() => cold.forms.edit("send:session", { prompt: "Replacement", photos: [] })).toThrow();
    expect(f.rpc).toHaveBeenCalledTimes(1); const session = f.state.catalog!.sessions[0]; session.activeTurnId = "turn"; session.actions.start.available = false;
    await cold.forms.retry("send:session"); expect(f.rpc.mock.calls).toEqual([0, 1].map(() => ["turn.start", JSON.parse(frozen.encodedParams), frozen.id])); expect(f.saved()!.entries).toEqual([]);
  });
  it.each(["boot", "service"])("blocks a recovered request after its %s changes", async (changed) => {
    const f = fixture(); await lost(f); if (changed === "boot") f.observation.bootstrap!.bootId = "new"; else f.state.service.connectionId = "new";
    const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); await expect(cold.forms.retry("send:session")).rejects.toThrow(/unknown/);
    expect(cold.forms.state("send:session")?.command?.status).toBe("unknown"); expect(f.rpc).toHaveBeenCalledTimes(1); expect(f.saved()!.entries[0].intent?.unknown).toBe(true);
    expect(() => cold.forms.reset("send:session")).toThrow(); cold.forms.reset("send:session", true); await cold.flush(); expect(f.saved()!.entries).toEqual([]);
  });
  it.each([1000 + PHONE_COMMAND_RETENTION_MS, 999])("makes recovered expired/rolled-back intents unknown (%s)", async (now) => {
    const f = fixture(); await lost(f); f.time(now); const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize();
    expect(cold.forms.state("send:session")?.command?.status).toBe("unknown"); await expect(cold.forms.retry("send:session")).rejects.toThrow(/unknown/); expect(f.rpc).toHaveBeenCalledTimes(1);
  });
  it("never dispatches if durable preflight fails and preserves its original id for a later explicit retry", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit("send:session", draft); f.io.save.mockRejectedValue(new Error("Disk full"));
    await expect(b.forms.submit("send:session", () => f.actions.prepareStart("session", draft.prompt))).rejects.toThrow(/storage/); expect(f.rpc).not.toHaveBeenCalled(); expect(b.snapshot().problem).toBe("storage");
    f.io.save.mockImplementation(async (record) => { expect(record.entries[0].intent?.id).toBe("id-1"); }); await b.forms.retry("send:session"); expect(f.rpc.mock.calls[0][2]).toBe("id-1");
  });
  it("rechecks foreground and ledger expiry after a slow disk save", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit("send:session", draft);
    f.io.save.mockImplementationOnce(async () => { f.observation.foreground = false; }); await expect(b.forms.submit("send:session", () => f.actions.prepareStart("session", draft.prompt))).rejects.toThrow(/Return/); expect(f.rpc).not.toHaveBeenCalled();
    f.observation.foreground = true; f.io.save.mockImplementationOnce(async () => { f.time(1000 + PHONE_COMMAND_RETENTION_MS); }); await expect(b.forms.retry("send:session")).rejects.toThrow(/unknown/); expect(f.rpc).not.toHaveBeenCalled();
  });
  it("a failed success-cleanup restores a locked original intent, never a fresh unsent draft", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit("send:session", draft);
    f.rpc.mockImplementationOnce(async () => { f.io.save.mockRejectedValue(new Error("Cleanup failed")); return { turnId: "turn" }; });
    await expect(b.forms.submit("send:session", () => f.actions.prepareStart("session", draft.prompt))).resolves.toEqual({ turnId: "turn" }); expect(b.snapshot().problem).toBe("storage");
    const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); expect(cold.forms.locked("send:session")).toBe(true); expect(f.rpc).toHaveBeenCalledTimes(1);
  });
  it("preserves a steering request's old turn instead of steering its replacement", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); const session = f.state.catalog!.sessions[0]; session.activeTurnId = "old"; session.actions.steer.available = true;
    b.forms.edit("send:session", { prompt: "Steer", photos: [] }); f.rpc.mockRejectedValueOnce(new TypeError("Lost")); await expect(b.forms.submit("send:session", () => f.actions.prepareSteer("session", "old", "Steer"))).rejects.toThrow();
    session.activeTurnId = "replacement"; const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); f.rpc.mockResolvedValue({ accepted: false }); await cold.forms.retry("send:session");
    expect(f.rpc.mock.calls[1]).toEqual(["turn.steer", { sessionId: "session", turnId: "old", prompt: "Steer" }, "id-1"]); expect(f.saved()!.entries[0].draft.prompt).toBe("Steer"); expect(f.saved()!.entries[0].intent).toBeUndefined();
  });
  it("refuses every changed pairing owner without exposing or rewriting its drafts", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit("send:session", draft); await b.flush(); const previous = f.saved();
    for (const different of [{ ...owner, origin: "https://other.tailnet.ts.net" }, { ...owner, serverId: "other" }, { ...owner, deviceId: "other" }]) {
      const cold = f.bind(new ComposerJournal(f.io), different); await cold.initialize(); expect(cold.snapshot().problem).toBe("owner"); expect(cold.forms.draft("send:session", null)).toBeNull(); expect(cold.forms.locked("send:session")).toBe(true);
    }
    expect(f.saved()).toEqual(previous); expect(f.rpc).not.toHaveBeenCalled();
  });
  it("rejects duplicate sessions, invalid images, wrong-session/arbitrary commands and excess records", async () => {
    const f = fixture(); await lost(f); const record = f.saved()!;
    for (const changed of [ { ...record, entries: [...record.entries, ...record.entries] }, { ...record, entries: [{ ...record.entries[0], draft: { ...draft, photos: [{ ...photo, bytes: 900 }] } }] }, { ...record, entries: [{ ...record.entries[0], sessionId: "wrong" }] }, { ...record, entries: [{ ...record.entries[0], intent: { ...record.entries[0].intent, method: "approval.respond" } }] }, { ...record, entries: Array.from({ length: 21 }, (_, i) => ({ sessionId: String(i), draft })) } ]) expect(() => readComposerRecord(changed)).toThrow();
  });
  it("serializes rebind/forget behind queued saves and prevents late acknowledgements from restoring them", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); b.forms.edit("send:session", draft);
    const rebound = f.bind(); await rebound.initialize(); expect(rebound.forms.draft("send:session", null)).toEqual(draft); expect(b.forms.locked("send:session")).toBe(true);
    let answer!: (value: unknown) => void; f.rpc.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
    const send = rebound.forms.submit("send:session", () => f.actions.prepareStart("session", draft.prompt)); await vi.waitFor(() => expect(f.rpc).toHaveBeenCalledTimes(1));
    await f.journal.forget(); expect(f.saved()).toBeUndefined(); answer({ turnId: "turn" }); await send; expect(f.saved()).toBeUndefined(); expect(rebound.forms.locked("send:session")).toBe(true);
  });
  it("persists the picker destination before erasing the checkpoint and merges a crash duplicate once", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); const checkpoint = { version: 1 as const, id: "picker", owner, sessionId: "session", created: 1000, phase: "ready" as const, draft };
    const pickerStore = { load: async () => checkpoint, save: vi.fn(async () => {}), clear: vi.fn(async () => { expect(f.saved()!.entries[0].draft).toEqual(draft); }) };
    const picker = new PickerRecovery(pickerStore, async () => undefined, () => "picker", () => 1000); await picker.initialize(); await picker.stage("picker", owner, b.forms); expect(pickerStore.clear).toHaveBeenCalledOnce();
    const cold = f.bind(new ComposerJournal(f.io)); await cold.initialize(); const again = new PickerRecovery({ ...pickerStore, clear: async () => {} }, async () => undefined, () => "picker", () => 1000); await again.initialize(); await again.stage("picker", owner, cold.forms); expect(cold.forms.draft("send:session", null)).toEqual(draft); expect(f.rpc).not.toHaveBeenCalled();
  });

  it("holds the persisted picker destination while an unrelated form saves during checkpoint erase", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); const saveCheckpoint = vi.fn(async () => {});
    const picker = new PickerRecovery({ load: async () => ({ version: 1, id: "picker", owner, sessionId: "session", created: 1000, phase: "ready", draft }), save: saveCheckpoint, clear: async () => {
      b.forms.edit("task-message:other", "Unrelated completion"); await b.flush(); expect(f.saved()!.entries[0].draft).toEqual(draft);
    } }, async () => undefined, () => "picker", () => 1000);
    await picker.initialize(); await expect(picker.stage("picker", owner, b.forms)).rejects.toMatchObject({ reason: "changed" }); expect(saveCheckpoint).toHaveBeenCalledOnce(); expect(picker.snapshot().record?.draft).toEqual(draft); expect(f.rpc).not.toHaveBeenCalled();
  });
  it("refuses picker checkpoint deletion if its destination cannot be saved", async () => {
    const f = fixture(), b = f.bind(); await b.initialize(); const clear = vi.fn(async () => {}), picker = new PickerRecovery({ load: async () => ({ version: 1, id: "picker", owner, sessionId: "session", created: 1000, phase: "ready", draft }), save: async () => {}, clear }, async () => undefined, () => "picker", () => 1000);
    await picker.initialize(); f.io.save.mockRejectedValue(new Error("Disk")); await expect(picker.stage("picker", owner, b.forms)).rejects.toMatchObject({ reason: "storage" }); expect(clear).not.toHaveBeenCalled(); expect(b.forms.draft("send:session", null)).toBeNull();
  });
});
