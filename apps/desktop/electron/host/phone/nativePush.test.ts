import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Gateway } from "../../../../../packages/phone-client/gateway";
import { pinnedFetch } from "../../../../../packages/phone-client/nativeAuthority";
import { PhoneGateway, type PhoneGatewayOptions } from "./gateway";
import { phoneCommand } from "./commands";
import { FcmConfiguration } from "./fcmConfiguration";
import { PhoneServer } from "./server";
import type { FcmAttempt, FcmResult, FcmSender } from "./fcmProvider";
import { EncryptedNativePushStore } from "./nativePushStore";
import { NATIVE_PUSH_EVENT_LIFETIME_MS } from "../../../src/phoneContract";
import { fixtureFcmCredentials, fixtureFcmRegistration } from "./testFcm";
import { testEncryption } from "./testPush";
import { approval, input, gatewayFixture, ORIGIN, http } from "./testOperations";

const closers: Array<() => Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0)) await close(); vi.useRealTimers(); });
async function fixture(sender: FcmSender = async () => ({ outcome: "accepted" }), encryption = testEncryption(), configured = true, options: Partial<PhoneGatewayOptions> = {}) {
  const calls: FcmAttempt[] = [];
  const f = await gatewayFixture({ ...options, encryption, ...(configured ? { fcm: fixtureFcmCredentials } : {}),
    fcmSender: async (attempt) => { calls.push(attempt); return sender(attempt); } });
  closers.push(f.close); return { ...f, calls, encryption };
}
function registration(f: { port: number; token: string }, method: "PUT" | "DELETE" = "PUT", body: unknown = fixtureFcmRegistration(), origin: string | undefined = ORIGIN) {
  return new Promise<{ status: number; json: any }>((resolve, reject) => {
    const req = request({ host: "127.0.0.1", port: f.port, path: "/phone/api/v1/native-push-registration", method, agent: false,
      headers: { Host: `127.0.0.1:${f.port}`, Authorization: `Bearer ${f.token}`, ...(origin ? { Origin: origin } : {}), "Content-Type": "application/json" } }, (res) => {
      const chunks: Buffer[] = []; res.on("data", (c) => chunks.push(c)); res.on("error", reject);
      res.on("end", () => resolve({ status: res.statusCode!, json: JSON.parse(Buffer.concat(chunks).toString()) }));
    }); req.on("error", reject); req.end(method === "PUT" ? JSON.stringify(body) : undefined);
  });
}
const ended = (f: Awaited<ReturnType<typeof fixture>>, turnId = "turn", seq = 1) => f.service.emit({ jsonrpc: "2.0", method: "session.event",
  params: { event: { sessionId: "session", turnId, seq, event: { type: "turn_completed", status: "failed", stop_reason: "Sensitive failure or file path" } } } });
const notify = () => vi.advanceTimersByTimeAsync(2);
const state = (f: Awaited<ReturnType<typeof fixture>>) => new EncryptedNativePushStore(join(f.root, "phone"), f.encryption).state!;
const writeSenderFixture = (root: string) => {
  const file = join(root, "generated-firebase-fixture.json");
  writeFileSync(file, JSON.stringify({ type: "service_account", project_id: fixtureFcmCredentials.projectId,
    client_email: fixtureFcmCredentials.clientEmail, private_key: fixtureFcmCredentials.privateKey })); return file;
};
async function setupFixture(sender?: FcmSender) {
  let file: string | undefined;
  const pick = vi.fn(async () => file), f = await fixture(sender, undefined, false, { pickFcmFile: pick });
  file = writeSenderFixture(f.root); return { ...f, file, pick };
}

describe("local Firebase setup and sender replacement", () => {
  it("chooses without saving, confirms once, and never returns credentials or setup controls to phones", async () => {
    const f = await setupFixture();
    for (const command of ["phonePrepareFcmSender", "phoneRemoveFcmSender"] as const)
      await expect(phoneCommand(f.gateway, command, { path: f.file, privateKey: "remote-value" })).rejects.toThrow("The phone request is invalid");
    expect(f.pick).not.toHaveBeenCalled();
    const preview = await phoneCommand(f.gateway, "phonePrepareFcmSender", {}) as NonNullable<Awaited<ReturnType<PhoneGateway["prepareFcmSender"]>>>;
    expect(f.gateway.getStatus().nativePush?.configured).toBe(false);
    expect(existsSync(join(f.root, "phone", "fcm-sender.json"))).toBe(false);
    expect(preview).toMatchObject({ projectId: fixtureFcmCredentials.projectId, replacing: false });
    const status = await phoneCommand(f.gateway, "phoneConfirmFcmSender", { importId: preview.importId });
    expect(status).toMatchObject({ nativePush: { configured: true, available: true }, nativePushSetup: { available: true, stored: true } });
    for (const value of [status, (await http(f, "bootstrap")).json]) {
      const publicText = JSON.stringify(value); expect(publicText).not.toContain("privateKey"); expect(publicText).not.toContain("clientEmail"); expect(publicText).not.toContain(f.file);
    }
    expect((await http(f, "bootstrap")).json).not.toHaveProperty("nativePushSetup");
    await expect(phoneCommand(f.gateway, "phoneConfirmFcmSender", { importId: preview.importId })).rejects.toThrow("expired or was cancelled");
    expect(existsSync(f.file)).toBe(true);
  });
  it("cancels reviews and native chooser cancellation without changing the configured sender", async () => {
    const f = await setupFixture(), preview = (await f.gateway.prepareFcmSender())!;
    expect(f.gateway.cancelFcmSender(preview.importId)).toEqual({ cancelled: true });
    await expect(f.gateway.confirmFcmSender(preview.importId)).rejects.toThrow("expired or was cancelled");
    f.pick.mockResolvedValueOnce(undefined); expect(await f.gateway.prepareFcmSender()).toBeNull();
    expect(f.gateway.getStatus().nativePushSetup?.stored).toBe(false);
  });
  it.each(["remove", "quit"])("does not hold the lifecycle queue while choosing, or commit after %s", async (action) => {
    const f = await setupFixture(); let release!: (path: string) => void;
    f.pick.mockImplementationOnce(() => new Promise((resolve) => { release = resolve; }));
    const preparing = f.gateway.prepareFcmSender();
    await expect(f.gateway.prepareFcmSender()).rejects.toThrow("already being chosen");
    if (action === "remove") await f.gateway.removeFcmSender(); else await f.gateway.stop();
    release(f.file); await expect(preparing).rejects.toThrow("cancelled");
    expect(f.gateway.getStatus().nativePush?.configured).toBe(false);
  });
  it("aborts old work and resets registrations/events even when replacing the same project", async () => {
    vi.useFakeTimers(); const f = await setupFixture((a) => new Promise((_done, reject) => a.signal.addEventListener("abort", () => reject(new Error("aborted")), { once: true })));
    const first = (await f.gateway.prepareFcmSender())!; await f.gateway.confirmFcmSender(first.importId); await registration(f);
    ended(f); await notify(); const attempt = f.calls[0], old = state(f).senderGeneration;
    const next = (await f.gateway.prepareFcmSender())!; expect(next.replacing).toBe(true); await f.gateway.confirmFcmSender(next.importId);
    expect(attempt.signal.aborted).toBe(true); expect(() => attempt.guard()).toThrow();
    expect(state(f).senderGeneration).not.toBe(old); expect(state(f).registrations).toEqual([]); expect(state(f).items).toEqual([]);
    expect((await http(f, `native-push-events/${attempt.event.eventId}`)).status).toBe(404);
    expect((await http(f, "bootstrap")).json.device.pushSubscribed).toBe(false);
    await registration(f); await f.gateway.removeFcmSender();
    expect((await http(f, "bootstrap")).json.device.pushSubscribed).toBe(false); expect((await registration(f)).status).toBe(503);
    expect(new FcmConfiguration(join(f.root, "phone"), f.encryption).current?.credentials).toBeNull();
  });
  it("restores the same protected sender generation and accepted receipts without re-pairing or sending again", async () => {
    vi.useFakeTimers(); const f = await setupFixture(), preview = (await f.gateway.prepareFcmSender())!;
    await f.gateway.confirmFcmSender(preview.importId); await registration(f); ended(f); await notify();
    const before = state(f); expect(before.items[0].accepted).toBe(true); await f.gateway.stop();
    const sender = vi.fn(async () => ({ outcome: "accepted" as const }));
    const restored = new PhoneGateway({ directory: join(f.root, "phone"), staticRoot: join(f.root, "dist", "phone"),
      encryption: f.encryption, bridge: f.service.bridge, service: () => ({ connected: true, connectionId: f.service.bridge.connectionId }), fcmSender: sender });
    closers.unshift(() => restored.stop()); await restored.restore(); await notify();
    const boot = (await http(f, "bootstrap")).json;
    expect(boot.nativePush).toMatchObject({ configured: true, available: true }); expect(boot.device.pushSubscribed).toBe(true);
    expect(new EncryptedNativePushStore(join(f.root, "phone"), f.encryption).state).toEqual(before); expect(sender).not.toHaveBeenCalled();
  });
  it("resets the former queue after a crash between saving a new sender generation and initializing its queue", async () => {
    vi.useFakeTimers(); const f = await setupFixture(), preview = (await f.gateway.prepareFcmSender())!;
    await f.gateway.confirmFcmSender(preview.importId); await registration(f); ended(f); await notify();
    const oldEvent = f.calls[0].event, generation = state(f).senderGeneration; await f.gateway.stop();
    // Fixture-only commit simulates the first durable half of replacement.
    const saved = new FcmConfiguration(join(f.root, "phone"), f.encryption); saved.save(fixtureFcmCredentials);
    expect(saved.current!.generation).not.toBe(generation);
    const sender = vi.fn(async () => ({ outcome: "accepted" as const }));
    const restored = new PhoneGateway({ directory: join(f.root, "phone"), staticRoot: join(f.root, "dist", "phone"),
      encryption: f.encryption, bridge: f.service.bridge, service: () => ({ connected: true, connectionId: f.service.bridge.connectionId }), fcmSender: sender });
    closers.unshift(() => restored.stop());
    expect(restored.getStatus().devices[0].pushSubscribed).toBe(false); await restored.restore(); await notify();
    expect((await http(f, "bootstrap")).json.device.pushSubscribed).toBe(false); expect((await http(f, `native-push-events/${oldEvent.eventId}`)).status).toBe(404);
    expect(state(f).items).toEqual([]); expect(state(f).registrations).toEqual([]); expect(sender).not.toHaveBeenCalled();
  });
  it("fails closed on a configuration write failure and repairs corrupt state only on explicit removal", async () => {
    const f = await setupFixture(), preview = (await f.gateway.prepareFcmSender())!;
    const encrypt = vi.spyOn(f.encryption, "encrypt").mockImplementation(() => { throw new Error("secret-encryption-error"); });
    await expect(f.gateway.confirmFcmSender(preview.importId)).rejects.toThrow("Secure Firebase configuration");
    expect(f.gateway.getStatus().nativePush?.configured).toBe(false); expect((await registration(f)).status).toBe(503); encrypt.mockRestore();
    await f.gateway.removeFcmSender(); const next = (await f.gateway.prepareFcmSender())!; await f.gateway.confirmFcmSender(next.importId);
    await f.gateway.stop(); writeFileSync(join(f.root, "phone", "fcm-sender.json"), "corrupt-fixture-only");
    const restored = new PhoneGateway({ directory: join(f.root, "phone"), staticRoot: join(f.root, "dist", "phone"), encryption: f.encryption, service: () => ({ connected: false, connectionId: null }), pickFcmFile: f.pick });
    closers.unshift(() => restored.stop());
    expect(restored.getStatus().nativePushSetup).toMatchObject({ available: false, stored: true }); expect(restored.getStatus().nativePush?.configured).toBe(false);
    await expect(restored.prepareFcmSender()).rejects.toThrow("unavailable");
    expect((await restored.removeFcmSender()).nativePushSetup).toEqual({ available: true, stored: false });
  });
});
describe("authenticated native notification enrollment and event lookup", () => {
  it("reports absent Firebase honestly and keeps the Apple Web Push capability", async () => {
    const f = await fixture(undefined, undefined, false), bootstrap = (await http(f, "bootstrap")).json;
    expect(bootstrap.nativePush).toMatchObject({ provider: "fcm", configured: false, available: false });
    expect(bootstrap.features).toContain("push"); expect(bootstrap.features).not.toContain("native_push"); expect(bootstrap.push.available).toBe(true);
    expect((await registration(f)).status).toBe(503); expect(existsSync(join(f.root, "phone", "native-push.json"))).toBe(false);
  });
  it("protects enrollment by origin and device, rejects extra fields/projects and preserves idempotent registrations", async () => {
    const f = await fixture(), bootstrap = (await http(f, "bootstrap")).json;
    expect(bootstrap.nativePush).toMatchObject({ provider: "fcm", configured: true, available: true, projectId: fixtureFcmCredentials.projectId });
    expect(bootstrap.features).toContain("native_push");
    expect((await registration(f, "PUT", fixtureFcmRegistration(), "")).status).toBe(403);
    expect((await registration(f, "PUT", { ...fixtureFcmRegistration(), privateKey: "remote-key" })).status).toBe(400);
    expect((await registration(f, "PUT", { ...fixtureFcmRegistration(), projectId: "wrong-project" })).status).toBe(409);
    const enrolled = (await registration(f)).json, generation = state(f).registrations[0].generation;
    expect(enrolled).toEqual({ subscribed: true, registrationId: generation });
    expect((await registration(f)).json).toEqual(enrolled); expect(state(f).registrations[0].generation).toBe(generation);
    expect((await http(f, "bootstrap")).json.device.pushSubscribed).toBe(true);
    const { code } = await f.gateway.createPairingCode(), other = (await http(f, "pair", { code, name: "Second phone" })).json;
    expect((await registration({ ...f, token: other.token })).status).toBe(409);
    const text = readFileSync(join(f.root, "phone", "native-push.json"), "utf8");
    expect(text).not.toContain(fixtureFcmRegistration().token); expect(text).not.toContain("session"); expect(text).not.toContain("privateKey");
    for (let n = 0; n < 2; n++) expect((await registration(f, "DELETE")).json).toEqual({ subscribed: false });
    expect((await http(f, "bootstrap")).json.device.pushSubscribed).toBe(false);
  });
  it("resolves only a notification's paired owner and rechecks withdrawn decisions without issuing operations", async () => {
    vi.useFakeTimers(); const f = await fixture(); await registration(f);
    f.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: { ...approval, title: "Sensitive command" } }); await notify();
    const event = f.calls[0].event, path = `native-push-events/${event.eventId}`;
    expect((await http(f, path)).json).toEqual(event); expect(JSON.stringify(event)).not.toContain("Sensitive");
    const { code } = await f.gateway.createPairingCode(), other = (await http(f, "pair", { code, name: "Other phone" })).json;
    expect((await http({ ...f, token: other.token }, path)).status).toBe(404);
    const sentBefore = f.service.sent.length; await http(f, path); expect(f.service.sent).toHaveLength(sentBefore);
    f.service.bridge.respond(71, {}); expect((await http(f, path)).status).toBe(404); expect(state(f).items).toEqual([]);
    ended(f); await notify(); const finished = `native-push-events/${f.calls.at(-1)!.event.eventId}`;
    await vi.advanceTimersByTimeAsync(3600001); expect((await http(f, finished)).status).toBe(200);
    vi.setSystemTime(Date.now() + NATIVE_PUSH_EVENT_LIFETIME_MS); expect((await http(f, finished)).status).toBe(404);
  });
  it("exercises the shared client against real HTTP enrollment/read/unregister routes", async () => {
    let sent!: () => void; const submitted = new Promise<void>((resolve) => { sent = resolve; });
    const f = await fixture(async () => { sent(); return { outcome: "accepted" }; });
    const requestFetch = pinnedFetch(ORIGIN, async (url, init) => {
      const reply = await fetch(`http://127.0.0.1:${f.port}${new URL(String(url)).pathname}`, init);
      return new Response(await reply.text(), { status: reply.status, headers: reply.headers });
    });
    const gateway = new Gateway(f.token, requestFetch);
    expect(await gateway.registerNativePush(fixtureFcmRegistration())).toEqual({ subscribed: true, registrationId: state(f).registrations[0].generation });
    ended(f); await submitted; expect(f.calls[0].registrationId).toBe(state(f).registrations[0].generation);
    expect(await gateway.nativePushEvent(f.calls[0].event.eventId)).toEqual(f.calls[0].event);
    await expect(gateway.nativePushEvent("../../elsewhere")).rejects.toThrow("Invalid notification event");
    expect(await gateway.unregisterNativePush()).toEqual({ subscribed: false });
    await expect(gateway.nativePushEvent(f.calls[0].event.eventId)).rejects.toMatchObject({ status: 404, code: "notification_unavailable" });
  });
});
describe("desktop tools' approvals", () => {
  /**
   * Synchord's own browser asks before an Agent drives it, and that question
   * is the same approval as any other: a phone asked for approvals hears of
   * it (Grok Build's browser request reached no phone).
   */
  it("tells a phone of the browser tool's allow-once question", async () => {
    vi.useFakeTimers(); const f = await fixture(); await registration(f);
    const browser = { sessionId: "session", turnId: "turn", approvalId: "6a5d3f40-5fae-425e-b857-0de373cdf893",
      title: "Open http://127.0.0.1:8765/ in Synchord's browser",
      options: [{ optionId: "accept", label: "Allow once" }, { optionId: "for_the_conversation", label: "Allow this site for the conversation" },
        { optionId: "on_this_site_always", label: "Always allow on this site" }, { optionId: "decline", label: "Deny" }],
      detail: { tool: { type: "text", input: { text: "Page: http://127.0.0.1:8765/\nAction: open" } } } };
    f.service.emit({ jsonrpc: "2.0", id: 81, method: "approval.request", params: browser }); await notify();
    expect(f.calls.map((call) => call.event.kind)).toEqual(["approval"]);
  });
});
describe("native queue lifecycle, privacy and bounded retries", () => {
  it("records each live event before sending, deduplicates replays and honors notification preferences", async () => {
    vi.useFakeTimers(); let f!: Awaited<ReturnType<typeof fixture>>;
    f = await fixture(async (a) => {
      const q = state(f).items.find((q) => q.event.eventId === a.event.eventId); expect(q!.attempts).toBe(1); return { outcome: "accepted" };
    }); await registration(f);
    f.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval }); await notify();
    f.service.emit({ jsonrpc: "2.0", id: 72, method: "input.request", params: input }); await notify();
    ended(f); await notify(); ended(f, "turn", 2); await notify();
    expect(f.calls.map((c) => c.event.kind)).toEqual(["approval", "input", "turn_completed"]);
    expect(state(f).items.every((q) => q.accepted)).toBe(true);
    await registration(f, "PUT", { ...fixtureFcmRegistration(), notifications: { approval: false, input: true, turnCompleted: false } });
    ended(f, "different-turn", 3); await notify(); expect(f.calls).toHaveLength(3);
  });
  it.each(["revoke", "rotate", "origin", "disable", "disconnect", "answer"])("cancels in-flight decisions when %s wins", async (action) => {
    vi.useFakeTimers(); const f = await fixture((a) => new Promise<FcmResult>((_done, reject) => a.signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true })));
    await registration(f); f.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval }); await notify();
    const a = f.calls[0]; expect(a.signal.aborted).toBe(false);
    if (action === "revoke") await f.gateway.revokeDevice(f.device.id);
    else if (action === "rotate") await registration(f, "PUT", fixtureFcmRegistration("rotated-registration-token"));
    else if (action === "origin") await f.gateway.configure({ publicOrigin: "https://new.example.ts.net" });
    else if (action === "disable") await f.gateway.configure({ enabled: false });
    else if (action === "disconnect") await f.service.bridge.disconnect();
    else f.service.bridge.respond(71, {});
    expect(a.signal.aborted).toBe(true); expect(() => a.guard()).toThrow(); expect(state(f).items).toEqual([]);
  });
  it("cancels before a disabled gateway waits for its old listener to close", async () => {
    vi.useFakeTimers(); const f = await fixture((a) => new Promise<FcmResult>((_done, reject) => a.signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true })));
    await registration(f); ended(f); await notify();
    let entered!: () => void, release!: () => void;
    const started = new Promise<void>((done) => { entered = done; }), held = new Promise<void>((done) => { release = done; });
    const original = PhoneServer.prototype.close, spy = vi.spyOn(PhoneServer.prototype, "close").mockImplementationOnce(async function (this: PhoneServer) { entered(); await held; await original.call(this); });
    const disabled = f.gateway.configure({ enabled: false });
    try { await started; expect(f.calls[0].signal.aborted).toBe(true); expect(state(f).items).toEqual([]); }
    finally { release(); await disabled; spy.mockRestore(); }
  });
  it("retries at most four times under the same event and removes only proven invalid registrations", async () => {
    vi.useFakeTimers(); const f = await fixture(async () => ({ outcome: "retry", retryAfter: "60" })); await registration(f); ended(f); await notify();
    await vi.advanceTimersByTimeAsync(60000 * 5); expect(f.calls).toHaveLength(4);
    expect(new Set(f.calls.map((a) => a.event.eventId)).size).toBe(1); expect(state(f).registrations).toHaveLength(1);
    const missing = await fixture(async () => ({ outcome: "unregistered" })); await registration(missing); ended(missing); await notify();
    expect(state(missing).registrations).toEqual([]); expect(state(missing).items).toEqual([]);
    const rejected = await fixture(async () => ({ outcome: "rejected" })); await registration(rejected); ended(rejected); await notify();
    expect(state(rejected).registrations[0].blocked).toBe(true); expect(state(rejected).items).toEqual([]);
    expect(rejected.gateway.getStatus().devices[0].pushSubscribed).toBe(false); expect(rejected.gateway.getStatus().nativePush!.lastError).toMatch(/Firebase rejected/);
  });
  it("honors FCM's quota retry floor even with a shorter Retry-After header", async () => {
    vi.useFakeTimers(); const f = await fixture(async () => ({ outcome: "retry", retryAfter: "1", minimumRetryMs: 60000 }));
    await registration(f); ended(f); await notify(); await vi.advanceTimersByTimeAsync(59000); expect(f.calls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1000); expect(f.calls).toHaveLength(2);
  });
  it("bounds records to 64 per device by dropping the oldest, and does not run concurrent sends for one phone", async () => {
    vi.useFakeTimers(); const f = await fixture((a) => new Promise<FcmResult>((_done, reject) => a.signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true })));
    await registration(f); ended(f, "turn-0", 1); await notify(); expect(f.calls).toHaveLength(1);
    for (let n = 1; n < 66; n++) ended(f, `turn-${n}`, n + 1);
    await notify(); expect(state(f).items).toHaveLength(64); expect(f.calls).toHaveLength(1);
    const kept = state(f).items.map((q) => q.event.turnId);
    // The reminder being sent stays; the next oldest two made room.
    expect(kept[0]).toBe("turn-0"); expect(kept).not.toContain("turn-1"); expect(kept).not.toContain("turn-2"); expect(kept.at(-1)).toBe("turn-65");
    expect(f.gateway.getStatus().nativePush!.lastError).toBeUndefined();
  });
  it("drops delivered reminders before undelivered ones when the queue is full", async () => {
    vi.useFakeTimers(); const f = await fixture(); await registration(f);
    for (let n = 0; n < 64; n++) { ended(f, `turn-${n}`, n + 1); await notify(); }
    expect(state(f).items.every((q) => q.accepted)).toBe(true);
    ended(f, "turn-64", 65); await notify();
    expect(state(f).items).toHaveLength(64); expect(state(f).items.map((q) => q.event.turnId)).not.toContain("turn-0");
  });
  it("sends in the phone's language and keeps a tapped reminder openable for a day", async () => {
    vi.useFakeTimers(); const f = await fixture(); await registration(f, "PUT", { ...fixtureFcmRegistration(), locale: "ja" }); ended(f); await notify();
    expect(f.calls[0].locale).toBe("ja");
    const event = f.calls[0].event; expect(event.expiresAtUnixMs - Date.now()).toBeGreaterThan(23 * 60 * 60 * 1000);
    await vi.advanceTimersByTimeAsync(3 * 60 * 60 * 1000);
    expect((await http(f, `native-push-events/${event.eventId}`)).status).toBe(200);
    expect((await registration(f, "PUT", { ...fixtureFcmRegistration(), locale: "fr" })).status).toBe(400);
  });
  it("withdraws an old notification when a request ID is reused and never looks up the replacement target", async () => {
    vi.useFakeTimers(); const f = await fixture(); await registration(f);
    f.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval }); await notify(); const old = f.calls[0].event;
    f.service.bridge.respond(71, {}); f.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: { ...approval, turnId: "new-turn" } }); await notify();
    expect(f.calls[1].event.requestId).not.toBe(old.requestId); expect(f.calls[1].event.turnId).toBe("new-turn");
    expect((await http(f, `native-push-events/${old.eventId}`)).status).toBe(404);
  });
  it("preserves accepted event receipts through a host restart without replaying historical notifications", async () => {
    vi.useFakeTimers(); const f = await fixture(); await registration(f); ended(f); await notify();
    const event = f.calls[0].event; await f.gateway.stop(); const sends = vi.fn(async () => ({ outcome: "accepted" as const }));
    const restarted = new PhoneGateway({ directory: join(f.root, "phone"), staticRoot: join(f.root, "dist", "phone"), bridge: f.service.bridge,
      service: () => ({ connected: true, connectionId: f.service.bridge.connectionId }), encryption: f.encryption, fcm: fixtureFcmCredentials, fcmSender: sends });
    closers.unshift(() => restarted.stop()); await restarted.restore(); await notify();
    expect(sends).not.toHaveBeenCalled(); expect((await http(f, `native-push-events/${event.eventId}`)).json).toEqual(event);
    expect((await registration(f)).status).toBe(200); expect((await http(f, `native-push-events/${event.eventId}`)).status).toBe(200);
  });
  it("fails closed on unavailable/corrupt/tampered storage and never submits after a failed durable write", async () => {
    vi.useFakeTimers(); const crypto = testEncryption(); crypto.setAvailable(false); const unavailable = await fixture(undefined, crypto);
    expect((await registration(unavailable)).status).toBe(503); expect(existsSync(join(unavailable.root, "phone", "native-push.json"))).toBe(false);
    const f = await fixture(); await registration(f); const path = join(f.root, "phone", "native-push.json"), before = readFileSync(path, "utf8");
    f.encryption.encrypt = () => { throw new Error("private storage fault"); }; ended(f); await notify();
    expect(f.calls).toEqual([]); expect(f.gateway.getStatus().nativePush!.available).toBe(false); expect(readFileSync(path, "utf8")).toBe(before);
    const g = await fixture(), other = join(g.root, "phone", "native-push.json"), outer = JSON.parse(readFileSync(other, "utf8"));
    const sealed = Buffer.from(outer.sealed, "base64"); sealed[16] ^= 1; const tampered = JSON.stringify({ version: 1, sealed: sealed.toString("base64") }); writeFileSync(other, tampered);
    expect(new EncryptedNativePushStore(join(g.root, "phone"), g.encryption).available).toBe(false); expect(readFileSync(other, "utf8")).toBe(tampered);
    writeFileSync(other, "corrupt"); const broken = new EncryptedNativePushStore(join(g.root, "phone"), g.encryption);
    expect(() => broken.initialize(fixtureFcmCredentials.projectId)).toThrow(); expect(readFileSync(other, "utf8")).toBe("corrupt");
  });
});
