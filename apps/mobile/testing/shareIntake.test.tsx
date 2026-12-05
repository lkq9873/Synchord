import { describe, expect, it, vi } from "vitest";
import { readShareRecord, ShareInbox, type ShareRecord, type ShareStore } from "../src/client/shares";
import { ShareIntake, type CapturedShare, type ShareIntakePort } from "../src/client/shareIntake";
import { readCapturedShare, nativeShareIntake } from "../src/client/nativeShareIntake";
import { NativeModules } from "react-native";

const owner = { origin: "https://fixture.tailnet.ts.net", serverId: "desktop", deviceId: "phone" };
const id = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee", nextId = "bbbbbbbb-cccc-4ddd-8eee-ffffffffffff";
const captured = (id = "first"): CapturedShare => ({ id, payloads: [{ value: "Private 日本語" }] });
function fixture(initial?: unknown) {
  let saved = structuredClone(initial), serial = 0, current: CapturedShare | undefined = captured();
  const store = { load: vi.fn(async () => structuredClone(saved)), save: vi.fn(async (record: ShareRecord) => { saved = structuredClone(record); }), clear: vi.fn(async () => { saved = undefined; }) } satisfies ShareStore;
  const port: ShareIntakePort = { peek: vi.fn(async () => current), acknowledge: vi.fn(async (id) => { if (current?.id === id) current = undefined; }), clear: vi.fn(async () => { current = undefined; }) };
  const open = async () => { const inbox = new ShareInbox(undefined, { store, uuid: () => `receipt-${++serial}` }); await inbox.initialize(); const intake = new ShareIntake(inbox, port); intake.configure(owner, true); return { inbox, intake }; };
  return { open, store, port, saved: () => saved as ShareRecord | undefined, current: () => current, incoming: (value?: CapturedShare) => { current = value; } };
}

describe("saved share acknowledgement and overlapping original Intents", () => {
  it("saves encrypted-journal contents and its receipt before acknowledging exactly that Intent", async () => {
    const f = fixture(), { inbox, intake } = await f.open();
    vi.mocked(f.port.acknowledge).mockImplementation(async (id) => { expect(f.saved()!.entries[0].draft!.prompt).toBe("Private 日本語"); expect(f.saved()!.intakes).toEqual([id]); f.incoming(); });
    await intake.read(); expect(inbox.snapshot().entries).toHaveLength(1); expect(f.port.acknowledge).toHaveBeenCalledExactlyOnceWith("first");
  });
  it("preserves a newer Intent received while the older save is finishing, even with identical contents", async () => {
    const f = fixture(), { inbox, intake } = await f.open(), save = f.store.save.getMockImplementation()!;
    let replaced = false;
    f.store.save.mockImplementation(async (record) => { if (!replaced) { replaced = true; f.incoming(captured("second")); void intake.read(); } await save(record); });
    await Promise.all([intake.read(), intake.read()]);
    expect(inbox.snapshot().entries.map((entry) => entry.draft!.prompt)).toEqual(["Private 日本語", "Private 日本語"]);
    expect(f.saved()!.intakes).toEqual(["first", "second"]); expect(vi.mocked(f.port.acknowledge).mock.calls.map(([id]) => id)).toEqual(["first", "second"]);
  });
  it("never acknowledges a failed save, then retries its same receipt once storage recovers", async () => {
    const f = fixture(), { inbox, intake } = await f.open(), save = f.store.save.getMockImplementation()!;
    f.store.save.mockRejectedValue(new Error("Disk full")); await intake.read(); expect(f.port.acknowledge).not.toHaveBeenCalled(); expect(f.current()?.id).toBe("first");
    expect(inbox.snapshot().problem).toBe("storage"); f.store.save.mockImplementation(save); await inbox.retry(); await intake.read();
    expect(f.saved()!.entries).toHaveLength(1); expect(f.port.acknowledge).toHaveBeenCalledExactlyOnceWith("first");
  });
  it("retains processed receipts after source removal and JS restart, so a failed acknowledgement cannot restore discarded contents", async () => {
    const f = fixture(), { inbox, intake } = await f.open(); vi.mocked(f.port.acknowledge).mockRejectedValueOnce(new Error("Bridge failed"));
    await intake.read(); await inbox.discardAll(); expect(f.saved()!.entries).toEqual([]); expect(f.saved()!.intakes).toEqual(["first"]);
    const cold = await f.open(); await cold.intake.read(); expect(cold.inbox.snapshot().entries).toEqual([]); expect(f.current()).toBeUndefined();
  });
  it("leaves the latest raw Intent unacknowledged when three entries are already waiting", async () => {
    const f = fixture(), { inbox, intake } = await f.open();
    for (const value of ["One", "Two", "Three"]) inbox.receive([{ value }], owner);
    await inbox.flush(); await intake.read(); expect(f.port.acknowledge).not.toHaveBeenCalled(); expect(inbox.snapshot().notice).toBe("full");
    await inbox.discard(1); await intake.read(); expect(inbox.snapshot().entries).toHaveLength(3); expect(f.port.acknowledge).toHaveBeenCalledOnce();
  });
  it("pauses late native reads while pairing is being forgotten", async () => {
    const f = fixture(), { inbox, intake } = await f.open(); let finish!: (value: CapturedShare) => void;
    vi.mocked(f.port.peek).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const reading = intake.read(); intake.configure(undefined, false); await f.port.clear(); await inbox.discardAll(true); finish(captured()); await reading;
    expect(inbox.snapshot().entries).toEqual([]); expect(f.port.acknowledge).not.toHaveBeenCalled(); expect(f.saved()).toBeUndefined();
  });
  it("keeps a saved interrupted image checkpoint before native acknowledgement, without provider URI jobs", async () => {
    let saved: ShareRecord | undefined;
    const inbox = new ShareInbox(() => new Promise(() => {}), { uuid: () => "receipt", store: { load: async () => undefined, save: async (record) => { saved = record; }, clear: async () => {} } });
    await inbox.initialize(); const ack = vi.fn(async () => { expect(saved!.entries[0]).toMatchObject({ status: "error", error: "read", owner }); expect(JSON.stringify(saved)).not.toContain("content://"); });
    await inbox.intake("image-intent", [{ value: "Caption" }, { value: "content://private/photo", shareType: "image", mimeType: "image/png" }], owner, ack);
    expect(ack).toHaveBeenCalledOnce(); expect(inbox.snapshot().entries[0].status).toBe("preparing"); await inbox.discardAll(true);
  });
  it("upgrades old prepared inboxes in place and bounds distinct native receipts without persisting foreign fields", () => {
    expect(readShareRecord({ version: 1, serial: 0, entries: [] })).toEqual({ version: 2, serial: 0, entries: [], intakes: [] });
    for (const intakes of [undefined, ["one", "one"], [""], Array.from({ length: 33 }, (_, i) => String(i))]) expect(() => readShareRecord({ version: 2, serial: 0, entries: [], intakes })).toThrow();
    expect(() => readShareRecord({ version: 1, serial: 0, entries: [], intakes: [] })).toThrow();
    expect(JSON.stringify(readShareRecord({ version: 2, serial: 0, entries: [], intakes: ["one"], token: "fixture-only" }))).not.toContain("token");
  });
  it("retains only the latest 32 processed-Intent receipts across content discard and clears them on pairing removal", async () => {
    const f = fixture(), { inbox } = await f.open();
    for (let i = 0; i < 34; i++) { await inbox.intake(`intent-${i}`, captured().payloads, owner, async () => {}); await inbox.discardAll(); }
    expect(f.saved()!.intakes).toEqual(Array.from({ length: 32 }, (_, i) => `intent-${i + 2}`));
    expect(f.saved()!.entries).toEqual([]); await inbox.discardAll(true); expect(f.saved()).toBeUndefined();
  });
});

describe("bounded Android share bridge (native I/O simulated)", () => {
  it("validates native receipt identity and strips vendor extras before the inbox sees them", () => {
    expect(readCapturedShare(null)).toBeUndefined();
    expect(readCapturedShare({ id, payloads: [{ value: "Literal https://example.com", shareType: "text", token: "fixture-only" }], token: "fixture-only" })).toEqual({ id, payloads: [{ value: "Literal https://example.com", shareType: "text", mimeType: undefined }] });
    for (const raw of [{}, { id: "foreign", payloads: [] }, { id, payloads: [] }, { id, payloads: Array.from({ length: 10 }, () => ({ value: "x" })) }]) expect(() => readCapturedShare(raw)).toThrow();
  });
  it("bounds a hung provider without starting another native read, releasing only when the original read actually ends", async () => {
    vi.useFakeTimers(); let finish!: (value: unknown) => void;
    const bridge = { peek: vi.fn(() => new Promise((resolve) => { finish = resolve; })), acknowledge: vi.fn(async () => {}), clear: vi.fn(async () => {}) };
    (NativeModules as any).SynchordShareIntake = bridge;
    try {
      const read = nativeShareIntake.peek(), rejected = expect(read).rejects.toMatchObject({ reason: "read" }); await vi.advanceTimersByTimeAsync(20000); await rejected;
      await expect(nativeShareIntake.peek()).rejects.toMatchObject({ reason: "read" }); expect(bridge.peek).toHaveBeenCalledOnce();
      finish({ id, payloads: [{ value: "Old" }] }); await vi.advanceTimersByTimeAsync(0);
      bridge.peek.mockResolvedValue({ id: nextId, payloads: [{ value: "Next" }] }); expect(await nativeShareIntake.peek()).toMatchObject({ id: nextId });
    } finally { delete (NativeModules as any).SynchordShareIntake; vi.useRealTimers(); }
  });
});
