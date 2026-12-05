import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PhoneActions, type PhoneActionObservation } from "../../../packages/phone-client/operations";
import type { PhoneState } from "../../desktop/src/phoneContract";
import { ComposerJournal, readComposerRecord, type ComposerRecord } from "../src/client/composerJournal";
import { readShareRecord, ShareInbox, type ShareRecord, type ShareStore } from "../src/client/shares";
import { ShareReview } from "../src/ui/SharedContent";
import type { ComposerDraft, PickedPhoto } from "../src/client/photos";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
const owner = { origin: "https://fixture.tailnet.ts.net", serverId: "desktop", deviceId: "phone" };
const photo: PickedPhoto = { id: "photo", bytes: 8, attachment: { type: "image", name: "photo.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" } };
const incoming = [{ value: "Private words 日本語" }];
const bindings: Array<{ cancelPending(): void }> = [];
let root: Root | undefined, host: HTMLDivElement | undefined;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); for (const b of bindings.splice(0)) b.cancelPending(); });
function inboxFixture(initial?: unknown, importer = async () => photo) {
  let saved = structuredClone(initial), ids = 0;
  const store = { load: vi.fn(async () => structuredClone(saved)), save: vi.fn(async (record: ShareRecord) => { saved = structuredClone(record); }), clear: vi.fn(async () => { saved = undefined; }) } satisfies ShareStore;
  const open = () => new ShareInbox(importer, { store, uuid: () => `receipt-${++ids}` });
  return { store, open, saved: () => saved as ShareRecord | undefined };
}
function composerFixture(initial?: unknown) {
  let saved = structuredClone(initial), ids = 0;
  const store = { load: vi.fn(async () => structuredClone(saved)), save: vi.fn(async (record: ComposerRecord) => { saved = structuredClone(record); }), clear: vi.fn(async () => { saved = undefined; }) };
  const session = { sessionId: "session", title: "Original conversation", workspaceRoot: "project", workspacePath: "/project", agent: "antigravity" as const, agentVersion: "fixture", transport: "antigravity_server" as const, favorite: false, archived: false, createdAtUnixMs: 0, updatedAtUnixMs: 0, runtime: "ready" as const, live: true, pending: { approvals: 0, inputs: 0 }, actions: { start: { available: true }, steer: { available: false }, cancel: { available: false } } };
  const state: PhoneState = { revision: 1, service: { connected: true, connectionId: "service" }, pending: [], tasks: [], workflows: { revision: 0, observing: false, runs: [] }, catalog: { projects: [], sessions: [session] } };
  const observation: PhoneActionObservation = { foreground: true, socketOpen: true, socketGeneration: 1, stateGeneration: 1, bootstrapGeneration: 1, bootstrap: { bootId: "boot", features: ["operations"] }, state };
  const rpc = vi.fn(async (): Promise<unknown> => ({ turnId: "turn" }));
  const actions = new PhoneActions({ rpc: async <T,>() => await rpc() as T }, () => observation, () => `send-${++ids}`, () => 1000);
  const open = () => { const b = new ComposerJournal(store).binding(owner, (record) => actions.restoreCommand(record)); bindings.push(b); return b; };
  return { store, open, actions, rpc, session, saved: () => saved as ComposerRecord | undefined };
}
const contents = (b: ReturnType<ReturnType<typeof composerFixture>["open"]>) => b.forms.draft<ComposerDraft>("send:session", { prompt: "", photos: [] });
async function ready(f = inboxFixture()) { const inbox = f.open(); await inbox.initialize(); inbox.receive(incoming, owner); await inbox.flush(); return { ...f, inbox }; }
async function target() { const f = composerFixture(), b = f.open(); await b.initialize(); return { ...f, b }; }

describe("encrypted share inbox ownership and interrupted handoffs (fixture storage, actual commands)", () => {
  it("restores prepared text and normalized pictures without importing or sending again", async () => {
    const importer = vi.fn(async () => photo), f = inboxFixture(undefined, importer), inbox = f.open(); await inbox.initialize();
    inbox.receive([...incoming, { value: "content://fixture/private", shareType: "image", mimeType: "image/png" }], owner);
    await vi.waitFor(() => expect(inbox.snapshot().entries[0].status).toBe("ready")); await inbox.flush();
    const cold = f.open(); await cold.initialize(); expect(cold.snapshot().entries[0]).toMatchObject({ owner, draft: { prompt: incoming[0].value, photos: [photo] } });
    expect(importer).toHaveBeenCalledOnce(); expect(JSON.stringify(f.saved())).not.toContain("content://"); expect(JSON.stringify(f.saved())).not.toContain("token");
  });
  it("keeps three ordered receipts, preserves the sequence after restart, and admits intentional identical shares", async () => {
    const f = await ready(); f.inbox.receive(incoming); f.inbox.receive(incoming); f.inbox.receive([{ value: "Overflow" }]); await f.inbox.flush();
    expect(f.inbox.snapshot().notice).toBe("full"); const cold = f.open(); await cold.initialize(); expect(cold.snapshot().entries.map((row) => row.id)).toEqual([1, 2, 3]);
    await cold.discard(2); cold.receive(incoming); await cold.flush(); expect(f.saved()!.entries.map((row) => row.id)).toEqual([1, 3, 4]); expect(new Set(f.saved()!.entries.map((row) => row.receipt)).size).toBe(3);
  });
  it("turns a killed image preparation into a visible re-share request without retaining provider paths", async () => {
    let finish!: (value: PickedPhoto) => void; const f = inboxFixture(undefined, () => new Promise((resolve) => { finish = resolve; })), inbox = f.open(); await inbox.initialize();
    inbox.receive([{ value: "content://fixture/private", shareType: "image", mimeType: "image/png" }], owner); await inbox.flush();
    expect(JSON.stringify(f.saved())).not.toContain("content://"); const cold = f.open(); await cold.initialize(); expect(cold.snapshot().entries[0]).toMatchObject({ status: "error", error: "read" });
    await inbox.discardAll(); finish(photo); await vi.waitFor(() => expect(inbox.snapshot().entries).toEqual([])); await inbox.flush(); expect(f.saved()!.entries).toEqual([]);
  });
  it("keeps unreadable storage gated until retry or explicit erasure, without replacing its contents", async () => {
    const f = inboxFixture({ version: 99 }), inbox = f.open(); await inbox.initialize(); expect(inbox.available()).toBe(false); expect(inbox.snapshot().problem).toBe("invalid");
    inbox.receive(incoming, owner); expect(f.store.save).not.toHaveBeenCalled(); expect(inbox.snapshot().entries).toEqual([]);
    await inbox.discardAll(); expect(inbox.available()).toBe(true); inbox.receive(incoming, owner); await inbox.flush(); expect(f.saved()!.entries).toHaveLength(1);
  });
  it("retains unsaved contents and an honest storage error, then retries the same receipt", async () => {
    const f = inboxFixture(), inbox = f.open(); await inbox.initialize(); f.store.save.mockRejectedValue(new Error("Disk full")); inbox.receive(incoming, owner);
    await expect(inbox.flush()).rejects.toMatchObject({ reason: "storage" }); expect(inbox.snapshot().entries).toHaveLength(1); expect(inbox.snapshot().problem).toBe("storage");
    f.store.save.mockImplementation(async (record) => { expect(record.entries[0].receipt).toBe("receipt-1"); }); await inbox.retry(); expect(inbox.snapshot().problem).toBeUndefined();
  });
  it("validates decrypted entries, duplicate receipts/ids, owner/target and picture byte counts", async () => {
    const f = await ready(), record = f.saved()!, entry = record.entries[0];
    for (const changed of [ { ...record, entries: [entry, entry] }, { ...record, serial: 0 }, { ...record, entries: [{ ...entry, owner: { ...owner, origin: "http://localhost" } }] }, { ...record, entries: [{ ...entry, target: { owner: { ...owner, deviceId: "other" }, sessionId: "session" } }] }, { ...record, entries: [{ ...entry, draft: { prompt: "", photos: [{ ...photo, bytes: 100 }] } }] }, { ...record, entries: [{ ...entry, status: "preparing" }] }, { ...record, entries: [{ ...entry, draft: { prompt: "x".repeat(32769), photos: [] } }] } ]) expect(() => readShareRecord(changed)).toThrow();
    const sanitized = readShareRecord({ ...record, token: "fixture-only", entries: [{ ...entry, uri: "content://private" }] }); expect(JSON.stringify(sanitized)).not.toMatch(/token|content:\/\//);
  });
  it("saves the original target before atomically saving the destination and its receipt", async () => {
    const f = await ready(), c = await target(); c.b.forms.edit("send:session", { prompt: "Existing", photos: [] });
    const save = c.store.save.getMockImplementation()!; c.store.save.mockImplementation(async (record) => { expect(f.saved()!.entries[0].target).toEqual({ owner, sessionId: "session" }); expect(record.shares).toEqual([{ receipt: "receipt-1", sessionId: "session" }]); await save(record); });
    await f.inbox.stage(1, owner, "session", c.b.forms, c.b); expect(contents(c.b).prompt).toBe("Existing\n\n" + incoming[0].value); expect(f.saved()!.entries).toEqual([]); expect(c.rpc).not.toHaveBeenCalled();
  });
  it("merges the latest destination text/photos when another callback changes it during source persistence", async () => {
    const f = await ready(), c = await target(), save = f.store.save.getMockImplementation()!; c.b.forms.edit("send:session", { prompt: "Before await", photos: [] });
    let updated = false;
    f.store.save.mockImplementation(async (record) => {
      if (record.entries[0]?.target && !updated) { updated = true; c.b.forms.edit("send:session", { prompt: "Latest callback", photos: [photo] }); }
      await save(record);
    });
    await f.inbox.stage(1, owner, "session", c.b.forms, c.b); expect(contents(c.b)).toEqual({ prompt: "Latest callback\n\n" + incoming[0].value, photos: [photo] }); expect(c.saved()!.entries[0].draft).toEqual(contents(c.b)); expect(c.rpc).not.toHaveBeenCalled();
  });
  it("restores a failed source cleanup after the draft has already been sent, without adding or sending it again", async () => {
    const f = await ready(), c = await target(), save = f.store.save.getMockImplementation()!;
    f.store.save.mockImplementation(async (record) => { if (!record.entries.length) throw new Error("Cleanup failed"); await save(record); });
    await expect(f.inbox.stage(1, owner, "session", c.b.forms, c.b)).rejects.toMatchObject({ reason: "storage" });
    await c.b.forms.submit("send:session", () => c.actions.prepareStart("session", contents(c.b).prompt)); expect(c.rpc).toHaveBeenCalledOnce(); expect(c.saved()!.entries).toEqual([]); expect(c.saved()!.shares).toHaveLength(1); c.b.cancelPending();
    const cold = f.open(), destination = c.open(); await cold.initialize(); await destination.initialize(); f.store.save.mockImplementation(save);
    await cold.stage(1, owner, "session", destination.forms, destination); expect(contents(destination).prompt).toBe(""); expect(f.saved()!.entries).toEqual([]); expect(c.rpc).toHaveBeenCalledOnce();
  });
  it("does not add acknowledged old text/photos to the next received share", async () => {
    const f = await ready(), c = await target(); c.b.forms.edit("send:session", { prompt: "Already sent", photos: [photo] }); await c.b.forms.submit("send:session", () => c.actions.prepareStart("session", "Already sent", [photo.attachment]));
    await f.inbox.stage(1, owner, "session", c.b.forms, c.b); expect(contents(c.b)).toEqual({ prompt: incoming[0].value, photos: [] }); expect(c.saved()!.entries[0].draft).toEqual(contents(c.b)); expect(c.rpc).toHaveBeenCalledOnce();
  });
  it("does not restore an unacknowledged native Intent after its draft was added, sent and the JS inbox restarted", async () => {
    const f = inboxFixture(), inbox = f.open(), c = await target(); await inbox.initialize();
    await expect(inbox.intake("native-intent", incoming, owner, async () => { throw new Error("Native acknowledgement lost"); })).rejects.toThrow();
    await inbox.stage(1, owner, "session", c.b.forms, c.b);
    await c.b.forms.submit("send:session", () => c.actions.prepareStart("session", contents(c.b).prompt));
    expect(c.rpc).toHaveBeenCalledOnce(); const cold = f.open(); await cold.initialize(); const ack = vi.fn(async () => {});
    await cold.intake("native-intent", incoming, owner, ack);
    expect(cold.snapshot().entries).toEqual([]); expect(f.saved()!.intakes).toEqual(["native-intent"]); expect(ack).toHaveBeenCalledOnce(); expect(c.rpc).toHaveBeenCalledOnce();
  });
  it("refuses foreign pairing owners, fixed-target changes and locked composers before consuming contents", async () => {
    const f = await ready(), c = await target();
    for (const changed of [{ ...owner, origin: "https://other.tailnet.ts.net" }, { ...owner, serverId: "other" }, { ...owner, deviceId: "other" }]) await expect(f.inbox.stage(1, changed, "session", c.b.forms, c.b)).rejects.toMatchObject({ reason: "owner" });
    c.b.forms.edit("send:session", { prompt: "Existing", photos: [] }); c.rpc.mockRejectedValueOnce(new TypeError("Reply lost")); await expect(c.b.forms.submit("send:session", () => c.actions.prepareStart("session", "Existing"))).rejects.toThrow();
    await expect(f.inbox.stage(1, owner, "session", c.b.forms, c.b)).rejects.toMatchObject({ reason: "locked" }); expect(f.saved()!.entries[0].target).toBeUndefined(); expect(contents(c.b).prompt).toBe("Existing");
  });
  it("a failed destination save keeps the source and retries the same draft/receipt once", async () => {
    const f = await ready(), c = await target(), save = c.store.save.getMockImplementation()!; c.store.save.mockRejectedValue(new Error("Destination full"));
    await expect(f.inbox.stage(1, owner, "session", c.b.forms, c.b)).rejects.toMatchObject({ reason: "storage" }); expect(f.saved()!.entries).toHaveLength(1); expect(contents(c.b).prompt).toBe(incoming[0].value);
    c.store.save.mockImplementation(save); await f.inbox.stage(1, owner, "session", c.b.forms, c.b); expect(contents(c.b).prompt).toBe(incoming[0].value); expect(c.saved()!.entries[0].draft.prompt).toBe(incoming[0].value); expect(c.rpc).not.toHaveBeenCalled();
  });
  it("requires a checked original conversation if restart has no destination receipt, and keeps its original target", async () => {
    const f = await ready(), c = await target(); c.store.save.mockRejectedValue(new Error("Destination full")); await expect(f.inbox.stage(1, owner, "session", c.b.forms, c.b)).rejects.toThrow(); c.b.cancelPending();
    const cold = f.open(), fresh = await target(); await cold.initialize();
    await expect(cold.stage(1, owner, "other", fresh.b.forms, fresh.b, true)).rejects.toMatchObject({ reason: "changed" });
    await expect(cold.stage(1, owner, "session", fresh.b.forms, fresh.b)).rejects.toMatchObject({ reason: "changed" }); expect(contents(fresh.b).prompt).toBe("");
    await cold.stage(1, owner, "session", fresh.b.forms, fresh.b, true); expect(contents(fresh.b).prompt).toBe(incoming[0].value); expect(fresh.rpc).not.toHaveBeenCalled();
  });
  it("keeps receipt tombstones across a deliberate draft erase and prunes only receipts absent from the durable inbox", async () => {
    const c = await target(); await c.b.acceptShare("pending", "session", () => ({ prompt: "Already applied", photos: [] })); await c.b.acceptShare("orphan", "other", () => ({ prompt: "Other", photos: [] }));
    await c.b.erase(); expect(c.saved()!.entries).toEqual([]); expect(c.saved()!.shares).toHaveLength(2); c.b.reconcileShares(["pending"]); await c.b.flush(); expect(c.saved()!.shares).toEqual([{ receipt: "pending", sessionId: "session" }]);
    const cold = c.open(); await cold.initialize(); await cold.acceptShare("pending", "session", () => { throw new Error("Must not append"); }); expect(contents(cold).prompt).toBe(""); expect(c.rpc).not.toHaveBeenCalled();
  });
  it("upgrades v1/v2 in place without losing drafts/intents, and rejects duplicate or redirected receipt ids", () => {
    for (const version of [1, 2] as const) expect(readComposerRecord({ version, owner, entries: [{ sessionId: "session", draft: { prompt: "Legacy", photos: [] } }], ...(version === 2 ? { controls: [] } : {}) })).toMatchObject({ version: 3, entries: [{ draft: { prompt: "Legacy" } }], shares: [] });
    for (const shares of [[{ receipt: "one", sessionId: "session" }, { receipt: "one", sessionId: "other" }], [{ receipt: "", sessionId: "session" }], Array.from({ length: 101 }, (_, i) => ({ receipt: String(i), sessionId: "session" }))]) expect(() => readComposerRecord({ version: 3, owner, entries: [], controls: [], shares })).toThrow();
  });
  it("locks competing edits/erase during a slow destination commit and forgets behind pending writes", async () => {
    const f = await ready(), c = await target(), save = c.store.save.getMockImplementation()!; let finish!: () => void;
    c.store.save.mockImplementationOnce(async (record) => { await new Promise<void>((resolve) => { finish = resolve; }); await save(record); });
    const intake = f.inbox.stage(1, owner, "session", c.b.forms, c.b) as Promise<void>; const stopped = expect(intake).rejects.toMatchObject({ reason: "changed" }); await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
    expect(c.b.forms.locked("send:session")).toBe(true); expect(() => c.b.forms.edit("send:session", { prompt: "Overwrite", photos: [] })).toThrow(); await expect(c.b.erase()).rejects.toThrow();
    await f.inbox.discardAll(); finish(); await stopped; expect(f.saved()).toBeUndefined(); expect(c.rpc).not.toHaveBeenCalled();
  });
  it("retains an entry when its explicit deletion fails and cancels late decoder results after forgetting", async () => {
    const f = await ready(), save = f.store.save.getMockImplementation()!; f.store.save.mockRejectedValue(new Error("Erase failed")); await expect(f.inbox.discard(1)).rejects.toThrow(); expect(f.inbox.snapshot().entries).toHaveLength(1); f.store.save.mockImplementation(save); await f.inbox.discard(1); expect(f.saved()!.entries).toEqual([]);
    let finish!: (value: PickedPhoto) => void; const pending = inboxFixture(undefined, () => new Promise((resolve) => { finish = resolve; })), inbox = pending.open(); await inbox.initialize(); inbox.receive([{ value: "content://fixture/photo", shareType: "image", mimeType: "image/png" }], owner); await inbox.flush(); await inbox.discardAll(); finish(photo); await vi.waitFor(() => expect(inbox.snapshot().entries).toEqual([])); expect(pending.saved()).toBeUndefined();
  });
  it("exposes an explicit checked retry after an ambiguous cold handoff and never sends from the review UI", async () => {
    const record: ShareRecord = { version: 1, serial: 1, entries: [{ id: 1, receipt: "receipt-1", status: "ready", owner, draft: { prompt: incoming[0].value, photos: [] }, target: { owner, sessionId: "session" } }] };
    const f = inboxFixture(record), inbox = f.open(), c = await target(); await inbox.initialize(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
    const added = vi.fn(); await act(async () => root!.render(<ShareReview visible entry={inbox.snapshot().entries[0]} sessions={[c.session]} forms={c.b.forms} binding={c.b} inbox={inbox} owner={owner} active onLater={() => {}} onAdded={added} />));
    const click = async (text: string) => { const button = Array.from(host!.querySelectorAll("button")).find((item) => item.textContent === text); expect(button).toBeDefined(); await act(async () => button!.click()); };
    await click("加入这条对话的草稿"); expect(host.textContent).toContain("先核对原对话"); expect(added).not.toHaveBeenCalled();
    await click("已核对未加入或发送，重试加入"); expect(added).toHaveBeenCalledWith("session"); expect(contents(c.b).prompt).toBe(incoming[0].value); expect(c.rpc).not.toHaveBeenCalled();
  });
});
