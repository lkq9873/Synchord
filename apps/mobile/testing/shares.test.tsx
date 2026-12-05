import { act, StrictMode, useSyncExternalStore } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SharePayload } from "expo-sharing";
import { PhoneForms } from "../../../packages/phone-client/forms";
import type { PhoneCommand } from "../../../packages/phone-client/operations";
import { ShareInbox, type ShareOwner } from "../src/client/shares";
import { forgetShareIntake, useShareIntake } from "../src/client/useShareIntake";
import { simulateAppState, simulateLink } from "./nativeFixture";
import { ShareStorage } from "../src/ui/SharedContent";
import type { ComposerDraft, PickedPhoto } from "../src/client/photos";
const sdk = vi.hoisted(() => ({ raw: [] as SharePayload[], get: vi.fn(), clear: vi.fn(), acknowledge: vi.fn(), resolved: vi.fn() }));
vi.mock("../src/client/nativeShareIntake", () => ({ nativeShareIntake: { peek: sdk.get, clear: sdk.clear, acknowledge: sdk.acknowledge } }));
(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
const owner: ShareOwner = { origin: "https://fixture.tailnet.ts.net", serverId: "desktop", deviceId: "phone" };
const image: SharePayload = { value: "content://photos/one", shareType: "image", mimeType: "image/png" };
const photo: PickedPhoto = { id: "one", bytes: 8, attachment: { type: "image", name: "one.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" } };
const draft = (forms: PhoneForms) => forms.draft<ComposerDraft>("send:session", { prompt: "", photos: [] });
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); simulateAppState("active"); vi.resetAllMocks(); sdk.raw = []; });
async function fixture(inbox: ShareInbox) {
  prepareSdk();
  function Screen() { useShareIntake(inbox, { ...owner, name: "Fixture", version: 1, token: "fixture-only" }); const view = useSyncExternalStore(inbox.subscribe, inbox.snapshot); return <><span>{view.entries.length}:{view.problem ?? view.notice}</span><ShareStorage inbox={inbox} view={view} /></>; }
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<StrictMode><Screen /></StrictMode>));
}
function prepareSdk() {
  let source: SharePayload[] | undefined, serial = 0, id = "";
  sdk.get.mockImplementation(async () => {
    if (!sdk.raw.length) return;
    if (source !== sdk.raw) { source = sdk.raw; id = `native-${++serial}`; }
    return { id, payloads: sdk.raw };
  });
  sdk.clear.mockImplementation(async () => { sdk.raw = []; });
  sdk.acknowledge.mockImplementation(async () => { await sdk.clear(); });
}
describe("Android raw share intake and local draft ownership (SDK events simulated)", () => {
  it("forgets the latest unclaimed SDK intent and inbox together, preserving contents if native clear fails", async () => {
    const inbox = new ShareInbox(); inbox.receive([{ value: "Waiting" }], owner); sdk.raw = [{ value: "Unclaimed" }]; sdk.clear.mockImplementationOnce(() => { throw new Error("Native clear failed"); });
    await expect(forgetShareIntake(inbox)).rejects.toThrow(); expect(inbox.snapshot().entries).toHaveLength(1);
    sdk.clear.mockImplementation(() => { sdk.raw = []; }); await forgetShareIntake(inbox); expect(sdk.raw).toEqual([]); expect(inbox.snapshot().entries).toEqual([]);
  });
  it("waits for secure pairing and inbox loading before claiming a cold share for its original owner", async () => {
    const inbox = new ShareInbox(); sdk.raw = [{ value: "Cold share" }]; prepareSdk();
    function Screen({ enabled }: { enabled: boolean }) { useShareIntake(inbox, enabled ? { ...owner, name: "Fixture", version: 1, token: "fixture-only" } : undefined, enabled); return null; }
    host = document.createElement("div"); document.body.append(host); root = createRoot(host);
    await act(async () => root!.render(<StrictMode><Screen enabled={false} /></StrictMode>)); await act(async () => simulateLink("app.synchord.mobile://expo-sharing")); expect(sdk.get).not.toHaveBeenCalled();
    await act(async () => root!.render(<StrictMode><Screen enabled /></StrictMode>)); expect(inbox.snapshot().entries).toHaveLength(1); expect(inbox.snapshot().entries[0].owner).toEqual(owner); expect(sdk.clear).toHaveBeenCalledOnce();
  });
  it("claims a cold-start share once across effect replay and foreground/deep-link callbacks", async () => {
    const inbox = new ShareInbox(); sdk.raw = [{ value: "https://example.com/private?message=hello", shareType: "url", mimeType: "text/plain" }]; await fixture(inbox);
    await act(async () => { simulateAppState("background"); simulateAppState("active"); simulateLink("app.synchord.mobile://expo-sharing"); });
    expect(sdk.clear).toHaveBeenCalledTimes(1); expect(inbox.snapshot().entries).toHaveLength(1);
    expect(inbox.snapshot().entries[0].draft?.prompt).toBe("https://example.com/private?message=hello"); expect(sdk.resolved).not.toHaveBeenCalled();
  });
  it("reads warm shares even while active, ignores ordinary URLs and allows deliberate identical shares", async () => {
    const inbox = new ShareInbox(); await fixture(inbox); sdk.raw = [{ value: "Same words" }];
    await act(async () => simulateLink("https://example.com/other")); expect(inbox.snapshot().entries).toHaveLength(0);
    await act(async () => simulateLink("app.synchord.mobile://expo-sharing")); sdk.raw = [{ value: "Same words" }];
    await act(async () => simulateLink("app.synchord.mobile://expo-sharing")); expect(inbox.snapshot().entries.map((entry) => entry.id)).toEqual([1, 2]);
    expect(sdk.clear).toHaveBeenCalledTimes(2); expect(sdk.resolved).not.toHaveBeenCalled();
  });
  it("reports native read/clear failures without exposing provider URIs or duplicating a draft", async () => {
    const inbox = new ShareInbox(); await fixture(inbox); sdk.get.mockImplementation(() => { throw new Error("content://private/failure"); });
    await act(async () => simulateAppState("active")); expect(host.textContent).toContain("0:intake");
    sdk.raw = [{ value: "Keep unsent" }]; sdk.get.mockResolvedValue({ id: "kept-intent", payloads: sdk.raw }); sdk.clear.mockImplementation(() => { throw new Error("clear failed"); });
    await act(async () => inbox.retry());
    await act(async () => simulateLink("app.synchord.mobile://expo-sharing")); expect(inbox.snapshot().entries).toHaveLength(1);
    await act(async () => simulateAppState("active")); expect(inbox.snapshot().entries).toHaveLength(1);
    expect(host.textContent).toContain("避免重复分享"); sdk.get.mockImplementation(async () => sdk.raw.length ? { id: "kept-intent", payloads: sdk.raw } : undefined);
    sdk.clear.mockImplementation(async () => { sdk.raw = []; });
    const retry = [...host.querySelectorAll("button")].find((button) => button.textContent === "重试接收分享");
    expect(retry).toBeDefined(); await act(async () => retry!.click()); expect(inbox.snapshot().problem).toBeUndefined(); expect(inbox.snapshot().entries).toHaveLength(1); expect(sdk.acknowledge).toHaveBeenCalledTimes(2);
  });
  it("refuses whole mixed/unsupported shares and bounded invalid text without partial import", () => {
    const importer = vi.fn(), inbox = new ShareInbox(importer);
    for (const payloads of [
      [{ value: "Keep?" }, { value: "content://files/report", shareType: "file", mimeType: "application/pdf" }],
      [{ value: "file:///private/config.png", shareType: "image", mimeType: "image/png" }],
      [{ value: "https://example.com/photo.png", shareType: "image", mimeType: "image/png" }],
    ] as SharePayload[][]) { inbox.receive(payloads); expect(inbox.snapshot().entries.at(-1)?.error).toBe("unsupported"); }
    expect(importer).not.toHaveBeenCalled(); inbox.discardAll();
    for (const value of ["字".repeat(10923), "\ud800", "Null\x00text"]) { inbox.receive([{ value }]); expect(inbox.snapshot().entries.at(-1)?.error).toBe("text"); }
  });
  it("bounds the inbox, retains older shares and makes a dropped new intake visible", () => {
    const inbox = new ShareInbox(); for (const value of ["First", "Second", "Third", "Overflow"]) inbox.receive([{ value }]);
    expect(inbox.snapshot().entries.map((entry) => entry.draft?.prompt)).toEqual(["First", "Second", "Third"]); expect(inbox.snapshot().notice).toBe("full");
    inbox.clearNotice(); expect(inbox.snapshot().notice).toBeUndefined(); inbox.discard(1); inbox.receive([{ value: "Reshared" }]); expect(inbox.snapshot().entries.at(-1)?.draft?.prompt).toBe("Reshared");
  });
  it("serializes image work and rejects an unreadable batch without keeping partial pictures", async () => {
    let resolve!: (value: PickedPhoto) => void;
    const imports = vi.fn().mockResolvedValue(photo).mockReturnValueOnce(new Promise<PickedPhoto>((done) => { resolve = done; })).mockRejectedValueOnce(new Error("Cannot decode")), inbox = new ShareInbox(imports);
    inbox.receive([image, image]); inbox.receive([image]);
    expect(imports).toHaveBeenCalledTimes(1); resolve(photo);
    await expect.poll(() => inbox.snapshot().entries.map((entry) => entry.status)).toEqual(["error", "ready"]);
    expect(imports).toHaveBeenCalledTimes(3); expect(inbox.snapshot().entries[0].draft).toBeUndefined(); expect(inbox.snapshot().entries[1].draft?.photos).toHaveLength(1);
  });
  it("does not revive cancelled contents when an old decode finishes, and continues the next share", async () => {
    let resolve!: (value: PickedPhoto) => void;
    const imports = vi.fn().mockReturnValueOnce(new Promise<PickedPhoto>((done) => { resolve = done; })).mockResolvedValue(photo), inbox = new ShareInbox(imports);
    inbox.receive([image], owner); inbox.discardAll(); inbox.receive([image], owner); resolve(photo);
    await expect.poll(() => inbox.snapshot().entries[0]?.status).toBe("ready"); expect(inbox.snapshot().entries).toHaveLength(1); expect(inbox.snapshot().entries[0].id).toBe(2);
  });
  it("preserves desktop/pairing ownership and consumes only the explicitly staged receipt", () => {
    const inbox = new ShareInbox(), forms = new PhoneForms(); inbox.receive([{ value: "Original desktop" }], owner);
    for (const changed of [{ ...owner, origin: "https://other.tailnet.ts.net" }, { ...owner, serverId: "other" }, { ...owner, deviceId: "other" }]) expect(() => inbox.stage(1, changed, "session", forms)).toThrow("owner");
    expect(draft(forms).prompt).toBe(""); expect(inbox.snapshot().entries).toHaveLength(1);
    inbox.stage(1, owner, "session", forms); expect(draft(forms).prompt).toBe("Original desktop"); expect(() => inbox.stage(1, owner, "session", forms)).toThrow("read");
    inbox.receive([{ value: "Received before pairing" }]); inbox.stage(2, owner, "session", forms); expect(draft(forms).prompt).toBe("Original desktop\n\nReceived before pairing");
  });
  it("keeps shared text/photos together and leaves both intact after a locked send", async () => {
    const inbox = new ShareInbox(async () => photo), forms = new PhoneForms(); inbox.receive([{ value: "Caption" }, image], owner);
    await expect.poll(() => inbox.snapshot().entries[0].status).toBe("ready"); forms.edit("send:session", { prompt: "Existing", photos: [] });
    await expect(forms.submit("send:session", () => ({ status: "retryable", run: async () => { throw new Error("Reply lost"); } }) as unknown as PhoneCommand<unknown>)).rejects.toThrow("Reply lost");
    expect(() => inbox.stage(1, owner, "session", forms)).toThrow("locked"); expect(draft(forms).prompt).toBe("Existing"); expect(inbox.snapshot().entries[0].draft?.photos).toHaveLength(1);
    forms.reset("send:session", true); inbox.stage(1, owner, "session", forms); expect(draft(forms)).toEqual({ prompt: "Caption", photos: [photo] });
  });
  it("does not carry already acknowledged text into a new draft while the conversation is unmounted", async () => {
    const inbox = new ShareInbox(), forms = new PhoneForms(); forms.edit("send:session", { prompt: "Already sent", photos: [photo] });
    await forms.submit("send:session", () => ({ status: "completed", run: async () => ({ turnId: "turn" }) }) as unknown as PhoneCommand<unknown>);
    inbox.receive([{ value: "Next draft" }], owner); inbox.stage(1, owner, "session", forms);
    expect(draft(forms)).toEqual({ prompt: "Next draft", photos: [] });
  });
  it("keeps both drafts unchanged when combined UTF-8 text or picture count exceeds the gateway bound", async () => {
    const inbox = new ShareInbox(async () => photo), forms = new PhoneForms(); forms.edit("send:session", { prompt: "字".repeat(10920), photos: [] }); inbox.receive([{ value: "字字字字" }]);
    expect(() => inbox.stage(1, owner, "session", forms)).toThrow("text"); expect(draft(forms).prompt).toHaveLength(10920); expect(inbox.snapshot().entries).toHaveLength(1);
    inbox.discardAll(); forms.edit("send:session", { prompt: "Keep pictures", photos: Array.from({ length: 8 }, (_, i) => ({ ...photo, id: String(i) })) }); inbox.receive([image]);
    await expect.poll(() => inbox.snapshot().entries[0].status).toBe("ready"); expect(() => inbox.stage(2, owner, "session", forms)).toThrow("count");
    expect(draft(forms).photos).toHaveLength(8); expect(inbox.snapshot().entries[0].draft?.photos).toHaveLength(1);
  });
});
