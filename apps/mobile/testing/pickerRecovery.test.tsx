import { describe, expect, it, vi } from "vitest";
import { PickerRecovery, readCheckpoint, type PickerCheckpoint } from "../src/client/pickerRecovery";
import { PhoneForms } from "../../../packages/phone-client/forms";
import { PhoneActions, type PhoneActionObservation } from "../../../packages/phone-client/operations";

const owner = { origin: "https://fixture.tailnet.ts.net", serverId: "desktop", deviceId: "phone" };
const photo = { id: "photo", bytes: 8, attachment: { type: "image" as const, name: "recovered.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" } };
const checkpoint = (): PickerCheckpoint => ({ version: 1, id: "picker", owner, sessionId: "original", created: 1000, phase: "picking", draft: { prompt: "Original draft", photos: [] } });
function fixture(raw?: unknown) {
  let saved = raw;
  const io = { load: vi.fn(async () => saved), save: vi.fn(async (record: PickerCheckpoint) => { saved = structuredClone(record); }), clear: vi.fn(async () => { saved = undefined; }) };
  const pending = vi.fn(async () => undefined as typeof photo | undefined);
  const recovery = new PickerRecovery(io, pending, () => "picker", () => 1000);
  return { io, pending, recovery, saved: () => saved };
}
describe("persisted picker ownership (no native lifecycle acceptance)", () => {
  it("recovers the original owner/session once and only stages after explicit confirmation", async () => {
    const f = fixture(checkpoint()), forms = new PhoneForms(); f.pending.mockResolvedValue(photo);
    await Promise.all([f.recovery.initialize(), f.recovery.initialize()]);
    expect(f.pending).toHaveBeenCalledTimes(1); expect(f.io.save).toHaveBeenCalledTimes(1); expect(forms.draft("send:original", undefined)).toBeUndefined();
    expect(f.recovery.snapshot().record).toMatchObject({ owner, sessionId: "original", phase: "ready", draft: { photos: [photo] } });
    await f.recovery.resume(); expect(f.pending).toHaveBeenCalledTimes(1);
    await expect(f.recovery.stage("picker", { ...owner, deviceId: "different" }, forms)).rejects.toMatchObject({ reason: "owner" });
    expect(f.io.clear).not.toHaveBeenCalled(); await expect(f.recovery.stage("picker", owner, forms)).resolves.toBe("original");
    expect(forms.draft("send:original", null)).toEqual({ prompt: "Original draft", photos: [photo] });
    expect(forms.draft("send:another", undefined)).toBeUndefined(); expect(f.saved()).toBeUndefined();
    await expect(f.recovery.stage("picker", owner, forms)).rejects.toMatchObject({ reason: "busy" });
  });
  it("preserves a draft when the SDK has no photo, and checks again on explicit resume", async () => {
    const f = fixture(checkpoint()); await f.recovery.initialize(); expect(f.recovery.snapshot().record?.phase).toBe("picking");
    f.pending.mockResolvedValue(photo); await f.recovery.resume(); expect(f.recovery.snapshot().record?.draft.photos).toEqual([photo]);
  });
  it("drains orphan SDK results without guessing a pairing or session", async () => {
    const f = fixture(); f.pending.mockResolvedValue(photo); await f.recovery.initialize(); expect(f.recovery.snapshot().record).toBeUndefined(); expect(f.io.save).not.toHaveBeenCalled();
  });
  it("saves before opening the live picker and leaves ordinary selection ownership to its promise", async () => {
    const f = fixture(); await f.recovery.initialize(); const id = await f.recovery.begin(owner, "original", checkpoint().draft);
    expect(f.saved()).toMatchObject({ id, phase: "picking" }); const calls = f.pending.mock.calls.length;
    await f.recovery.resume(); expect(f.pending).toHaveBeenCalledTimes(calls);
    await f.recovery.finish(id, photo, checkpoint().draft); const forms = new PhoneForms(); forms.edit("send:original", checkpoint().draft);
    await f.recovery.stage(id, owner, forms); expect(forms.draft("send:original", null)).toEqual({ prompt: "Original draft", photos: [photo] });
  });
  it("refuses expired/future/invalid records, unsafe ownership and misleading encoded photos", () => {
    const valid = checkpoint();
    const bad = [null, { ...valid, version: 2 }, { ...valid, created: -86400001 }, { ...valid, created: 1001 },
      { ...valid, owner: { ...owner, origin: "https://example.com/phone" } }, { ...valid, owner: { ...owner, origin: "http://pc.tailnet.ts.net" } }, { ...valid, sessionId: "" },
      { ...valid, draft: { prompt: "x".repeat(32769), photos: [] } }, { ...valid, draft: { prompt: "x", photos: [{ ...photo, bytes: 9 }] } },
      { ...valid, draft: { prompt: "x", photos: [photo, photo] } }];
    for (const value of bad) expect(() => readCheckpoint(value, 1000)).toThrow();
    expect(readCheckpoint({ ...valid, token: "must-not-persist", owner: { ...owner, token: "must-not-persist" } }, 1000)).toEqual(valid);
  });
  it("rechecks age at handoff even if the app stayed open for more than a day", async () => {
    let time = 1000; const record = { ...checkpoint(), phase: "ready" as const };
    const io = { load: async () => record, save: vi.fn(), clear: vi.fn() };
    const recovery = new PickerRecovery(io, async () => undefined, () => "picker", () => time); await recovery.initialize();
    time += 86400001; await expect(recovery.stage("picker", owner, new PhoneForms())).rejects.toMatchObject({ reason: "invalid" });
    expect(io.clear).not.toHaveBeenCalled(); expect(recovery.snapshot().record).toEqual(record);
  });
  it("fails closed on unreadable storage and allows an explicit erase", async () => {
    const f = fixture(); f.io.load.mockRejectedValue(new Error("storage")); await f.recovery.initialize();
    expect(f.recovery.snapshot().problem).toBe("storage"); await expect(f.recovery.begin(owner, "original", checkpoint().draft)).rejects.toMatchObject({ reason: "busy" });
    expect(f.pending).not.toHaveBeenCalled(); await f.recovery.discard(); expect(f.recovery.snapshot()).toMatchObject({ loaded: true, record: undefined, problem: undefined });
  });
  it("never hands off a checkpoint when persistence or erasure fails", async () => {
    const f = fixture(); await f.recovery.initialize(); f.io.save.mockRejectedValueOnce(new Error("disk"));
    await expect(f.recovery.begin(owner, "original", checkpoint().draft)).rejects.toMatchObject({ reason: "storage" });
    expect(f.recovery.snapshot().recovered).toBe(true); const forms = new PhoneForms(); f.io.clear.mockRejectedValue(new Error("key"));
    await expect(f.recovery.stage("picker", owner, forms)).rejects.toMatchObject({ reason: "storage" }); expect(forms.draft("send:original", null)).toBeNull(); expect(f.recovery.snapshot().record).toBeDefined();
  });
  it("retains decoded images in memory if encrypted replacement fails", async () => {
    const f = fixture(checkpoint()); f.pending.mockResolvedValue(photo); f.io.save.mockRejectedValue(new Error("disk")); await f.recovery.initialize();
    expect(f.recovery.snapshot().record?.draft.photos).toEqual([photo]);
    const forms = new PhoneForms(); await f.recovery.stage("picker", owner, forms); expect(forms.draft("send:original", null)).toEqual({ prompt: "Original draft", photos: [photo] });
  });
  it("cancels late fallback photos when forgetting pairing during a read", async () => {
    const f = fixture(checkpoint()); let done!: (p: typeof photo) => void; f.pending.mockReturnValue(new Promise((resolve) => { done = resolve; }));
    const load = f.recovery.initialize(); await Promise.resolve(); await Promise.resolve(); await f.recovery.discard(); done(photo); await load;
    expect(f.saved()).toBeUndefined(); expect(f.recovery.snapshot().record).toBeUndefined(); expect(f.io.save).not.toHaveBeenCalled();
  });
  it("does not resurrect a live picker or repeat clear after concurrent forgetting", async () => {
    const f = fixture(); await f.recovery.initialize(); const id = await f.recovery.begin(owner, "original", checkpoint().draft);
    await Promise.all([f.recovery.discard(), f.recovery.discard()]); await f.recovery.finish(id, photo, checkpoint().draft);
    expect(f.io.clear).toHaveBeenCalledTimes(1); expect(f.saved()).toBeUndefined(); expect(f.recovery.snapshot().record).toBeUndefined();
  });
  it("keeps identical photos/text once and checks combined size before consuming", async () => {
    const record = { ...checkpoint(), phase: "ready" as const, draft: { prompt: "Original draft", photos: [photo] } };
    const f = fixture(record); await f.recovery.initialize(); const forms = new PhoneForms(); forms.edit("send:original", record.draft);
    await f.recovery.stage("picker", owner, forms); expect(forms.draft("send:original", null)).toEqual(record.draft);
    const g = fixture(record); await g.recovery.initialize(); forms.edit("send:original", { prompt: "Existing", photos: Array.from({ length: 8 }, (_, i) => ({ ...photo, id: `existing-${i}` })) });
    await expect(g.recovery.stage("picker", owner, forms)).rejects.toMatchObject({ reason: "images" }); expect(g.io.clear).not.toHaveBeenCalled();
  });
  it("keeps an existing unconfirmed command identity/content untouched", async () => {
    const f = fixture(checkpoint()); await f.recovery.initialize(); const forms = new PhoneForms(); forms.edit("send:original", { prompt: "Unknown request", photos: [] });
    const observation = { foreground: true, socketOpen: true, socketGeneration: 1, stateGeneration: 1, bootstrapGeneration: 1,
      bootstrap: { bootId: "boot", features: ["operations"] }, state: { service: { connected: true, connectionId: "service" }, catalog: { sessions: [{ sessionId: "original", actions: { start: { available: true } } }] } } } as PhoneActionObservation;
    const rpc = vi.fn().mockRejectedValue(new TypeError("reply lost")); const actions = new PhoneActions({ rpc }, () => observation, () => "original-id");
    await expect(forms.submit("send:original", () => actions.prepareStart("original", "Unknown request"))).rejects.toThrow();
    const command = forms.state("send:original")!.command;
    await expect(f.recovery.stage("picker", owner, forms)).rejects.toMatchObject({ reason: "locked" });
    expect(f.io.clear).not.toHaveBeenCalled(); expect(forms.state("send:original")!.command).toBe(command); expect(forms.draft("send:original", null)).toEqual({ prompt: "Unknown request", photos: [] });
  });
  it("refuses an acknowledged draft rather than resurrecting its old text", async () => {
    const f = fixture(checkpoint()); await f.recovery.initialize(); const forms = new PhoneForms();
    const command = { status: "completed", run: async () => ({ turnId: "already-accepted" }) };
    await forms.submit("send:original", () => command as any);
    await expect(f.recovery.stage("picker", owner, forms)).rejects.toMatchObject({ reason: "changed" }); expect(f.io.clear).not.toHaveBeenCalled();
  });
  it("restores the checkpoint if a request starts during erasure, retaining its exact id", async () => {
    const f = fixture(checkpoint()); await f.recovery.initialize(); const forms = new PhoneForms();
    const command = { id: "unconfirmed-id", status: "sending", run: () => new Promise(() => {}) };
    f.io.clear.mockImplementation(async () => { void forms.submit("send:original", () => command as any); });
    await expect(f.recovery.stage("picker", owner, forms)).rejects.toMatchObject({ reason: "locked" });
    expect(forms.state("send:original")?.command).toBe(command); expect(f.io.save).toHaveBeenCalledWith(checkpoint());
  });
  it("restores the checkpoint instead of replacing a draft changed while clearing", async () => {
    const f = fixture(checkpoint()); await f.recovery.initialize(); const forms = new PhoneForms();
    f.io.clear.mockImplementation(async () => { forms.edit("send:original", { prompt: "New draft", photos: [] }); });
    await expect(f.recovery.stage("picker", owner, forms)).rejects.toMatchObject({ reason: "changed" }); expect(f.io.save).toHaveBeenCalledWith(checkpoint());
    expect(forms.draft("send:original", null)).toEqual({ prompt: "New draft", photos: [] });
  });
});
