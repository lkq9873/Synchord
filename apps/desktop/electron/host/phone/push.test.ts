import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { createServer } from "node:net";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PhonePushPayload } from "../../../src/phoneContract";
import { PhoneGateway } from "./gateway";
import { PhoneServer } from "./server";
import { EncryptedPushStore } from "./pushStore";
import type { PushAttempt, PushResult, PushSender } from "./pushTransport";
import { decryptPush, pushSubscription, testEncryption } from "./testPush";
import { approval, input, gatewayFixture, ORIGIN, http } from "./testOperations";

const closers: Array<() => Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0)) await close(); vi.useRealTimers(); });
async function fixture(sender: PushSender = async () => ({ status: 202 }), encrypted = testEncryption()) {
  const calls: PushAttempt[] = [], encryption = encrypted;
  const f = await gatewayFixture({ encryption, pushSender: async (attempt) => { calls.push(attempt); return sender(attempt); } });
  closers.push(f.close); return { ...f, calls, encryption, sub: pushSubscription() };
}
function subscription(f: { port: number; token: string }, method: "PUT" | "DELETE", body?: unknown, origin: string | null = ORIGIN): Promise<{ status: number; json: any }> {
  return new Promise((resolve, reject) => {
    const req = request({ host: "127.0.0.1", port: f.port, path: "/phone/api/v1/push-subscription", method, agent: false,
      headers: { Host: `127.0.0.1:${f.port}`, Authorization: `Bearer ${f.token}`, ...(origin ? { Origin: origin } : {}), ...(body !== undefined ? { "Content-Type": "application/json" } : {}) } }, (res) => {
        const chunks: Buffer[] = []; res.on("data", (chunk) => chunks.push(chunk)); res.on("end", () => resolve({ status: res.statusCode!, json: JSON.parse(Buffer.concat(chunks).toString()) })); res.on("error", reject);
      }); req.on("error", reject); req.end(body === undefined ? undefined : JSON.stringify(body));
  });
}
const ended = (f: Awaited<ReturnType<typeof fixture>>, turnId = "turn", seq = 1) => f.service.emit({ jsonrpc: "2.0", method: "session.event",
  params: { event: { sessionId: "session", turnId, seq, event: { type: "turn_completed", status: "failed", stop_reason: "Sensitive failure text" } } } });
const notify = async () => { await vi.advanceTimersByTimeAsync(2); };
const data = (f: Awaited<ReturnType<typeof fixture>>) => new EncryptedPushStore(join(f.root, "phone"), f.encryption).state!;
const decode = (f: Awaited<ReturnType<typeof fixture>>, attempt: PushAttempt) => JSON.parse(decryptPush(attempt.body, f.sub.receiver, f.sub.auth).toString()) as PhonePushPayload;

describe("phone Web Push subscriptions and lifecycle", () => {
  it("exposes the public application key, protects subscription mutations and cleans idempotent deletion", async () => {
    const f = await fixture(); const bootstrap = (await http(f, "bootstrap")).json;
    expect(bootstrap.features).toContain("push"); expect(bootstrap.push).toMatchObject({ available: true, applicationServerKey: expect.any(String) });
    expect((await subscription(f, "PUT", f.sub.params, null)).status).toBe(403);
    expect((await subscription(f, "PUT", f.sub.params)).json).toEqual({ subscribed: true });
    expect((await http(f, "bootstrap")).json.device.pushSubscribed).toBe(true);
    expect(f.gateway.getStatus().devices[0].pushSubscribed).toBe(true);
    const { code } = await f.gateway.createPairingCode(); const other = (await http(f, "pair", { code, name: "Other phone" })).json;
    expect((await subscription({ ...f, token: other.token }, "PUT", f.sub.params)).status).toBe(409);
    expect((await subscription(f, "DELETE", undefined, null)).status).toBe(403);
    for (let i = 0; i < 2; i++) expect((await subscription(f, "DELETE")).json).toEqual({ subscribed: false });
    expect((await http(f, "bootstrap")).json.device.pushSubscribed).toBe(false);
    const text = readFileSync(join(f.root, "phone", "push.json"), "utf8");
    expect(text).not.toContain("privateKey"); expect(text).not.toContain(f.sub.params.subscription.endpoint); expect(text).not.toContain(f.sub.params.subscription.keys.auth);
  });
  it("fails closed without secure encryption and never creates plaintext key storage", async () => {
    const encryption = testEncryption(); encryption.setAvailable(false); const f = await fixture(undefined, encryption);
    expect((await http(f, "bootstrap")).json.push.available).toBe(false);
    expect((await subscription(f, "PUT", f.sub.params)).status).toBe(503);
    expect(existsSync(join(f.root, "phone", "push.json"))).toBe(false);
  });
  it("preserves corrupt/encryption-inaccessible state instead of regenerating a signing key", async () => {
    const f = await fixture(); const path = join(f.root, "phone", "push.json"); writeFileSync(path, "corrupt");
    const broken = new EncryptedPushStore(join(f.root, "phone"), f.encryption);
    expect(broken.available).toBe(false); expect(() => broken.initialize()).toThrow(); expect(readFileSync(path, "utf8")).toBe("corrupt");
  });
  it("refuses tampered ciphertext and a mismatched signing key without overwriting the file", async () => {
    const f = await fixture(), path = join(f.root, "phone", "push.json"), outer = JSON.parse(readFileSync(path, "utf8"));
    const sealed = Buffer.from(outer.sealed, "base64"); sealed[16] ^= 1;
    writeFileSync(path, JSON.stringify({ version: 1, sealed: sealed.toString("base64") }));
    expect(new EncryptedPushStore(join(f.root, "phone"), f.encryption).available).toBe(false);
    const state = JSON.parse(f.encryption.decrypt(Buffer.from(outer.sealed, "base64"))); state.key.publicKey = f.sub.params.subscription.keys.p256dh;
    const malformed = JSON.stringify({ version: 1, sealed: f.encryption.encrypt(JSON.stringify(state)).toString("base64") }); writeFileSync(path, malformed);
    const broken = new EncryptedPushStore(join(f.root, "phone"), f.encryption); expect(broken.available).toBe(false); expect(() => broken.initialize()).toThrow();
    expect(readFileSync(path, "utf8")).toBe(malformed);
  });
  it("persists a notification before submission and stops push when encrypted storage fails", async () => {
    vi.useFakeTimers(); const f = await fixture(); await subscription(f, "PUT", f.sub.params);
    const path = join(f.root, "phone", "push.json"), before = readFileSync(path, "utf8");
    f.encryption.encrypt = () => { throw new Error("Secure storage unavailable"); }; ended(f); await notify();
    expect(f.calls).toHaveLength(0); expect(f.gateway.getStatus().push!.available).toBe(false); expect(readFileSync(path, "utf8")).toBe(before);
    expect((await subscription(f, "PUT", f.sub.params)).status).toBe(503);
  });
  it("invalidates origin-bound subscriptions while preserving the VAPID key", async () => {
    const f = await fixture(); await subscription(f, "PUT", f.sub.params);
    const before = f.gateway.getStatus().push!.applicationServerKey;
    await f.gateway.configure({ publicOrigin: "https://new.example.ts.net" });
    expect(f.gateway.getStatus().push!.applicationServerKey).toBe(before); expect(f.gateway.getStatus().devices[0].pushSubscribed).toBe(false);
    expect(data(f).subscriptions).toEqual([]);
  });
  it("cleans known expiry and revocation and clears queues when disabled", async () => {
    vi.useFakeTimers(); const f = await fixture(async () => ({ status: 429, retryAfter: "60" }));
    f.sub.params.subscription.expirationTime = Date.now() + 1000; await subscription(f, "PUT", f.sub.params); ended(f); await notify();
    expect(Number(f.calls[0].headers.TTL)).toBe(0);
    await vi.advanceTimersByTimeAsync(1000); expect(f.gateway.getStatus().devices[0].pushSubscribed).toBe(false); expect(data(f).subscriptions).toEqual([]);
    f.sub.params.subscription.expirationTime = null; await subscription(f, "PUT", f.sub.params); ended(f, "second", 2); await notify();
    await f.gateway.configure({ enabled: false }); expect(data(f).queue).toEqual([]);
    await f.gateway.configure({ enabled: true }); await f.gateway.revokeDevice(f.device.id);
    expect(data(f).subscriptions).toEqual([]); expect(f.gateway.getStatus().devices).toEqual([]);
  });
  it.each(["disable", "origin"])("cancels push immediately on %s before waiting for an old listener to close", async (change) => {
    vi.useFakeTimers(); const f = await fixture((value) => new Promise<PushResult>((_resolve, reject) => value.signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true })));
    await subscription(f, "PUT", f.sub.params); ended(f); await notify(); const attempt = f.calls[0];
    const portProbe = createServer(); await new Promise<void>((resolve) => portProbe.listen(0, "127.0.0.1", resolve));
    const port = (portProbe.address() as { port: number }).port; await new Promise<void>((resolve) => portProbe.close(() => resolve()));
    let entered!: () => void, release!: () => void;
    const closing = new Promise<void>((resolve) => { entered = resolve; }), held = new Promise<void>((resolve) => { release = resolve; });
    const original = PhoneServer.prototype.close;
    const close = vi.spyOn(PhoneServer.prototype, "close").mockImplementationOnce(async function (this: PhoneServer) { entered(); await held; await original.call(this); });
    const configured = f.gateway.configure(change === "disable" ? { enabled: false } : { port, publicOrigin: "https://new.example.ts.net" });
    try {
      await closing; expect(attempt.signal.aborted).toBe(true); expect(() => attempt.guard()).toThrow(); expect(data(f).queue).toEqual([]);
      if (change === "origin") expect(data(f).subscriptions).toEqual([]);
    } finally { release(); await configured; close.mockRestore(); }
  });
});
describe("live notifications, cancellation and delivery outcomes", () => {
  it("sends new live approval/input/completion events once with generic visible payloads", async () => {
    vi.useFakeTimers(); const f = await fixture(); await subscription(f, "PUT", f.sub.params);
    f.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: { ...approval, title: "Sensitive command or file path" } }); await notify();
    f.service.emit({ jsonrpc: "2.0", id: 72, method: "input.request", params: { ...input, title: "Sensitive question" } }); await notify();
    ended(f); await notify(); ended(f, "turn", 2); await notify();
    const payloads = f.calls.map((attempt) => decode(f, attempt));
    expect(payloads.map((p) => p.kind)).toEqual(["approval", "input", "turn_completed"]);
    for (const p of payloads) { expect(p.version).toBe(1); expect(p.title).toBe("Synchord"); expect(p.url).toBe("/phone/#session=session"); expect(JSON.stringify(p)).not.toContain("Sensitive"); }
    expect(payloads[1].turnId).toBeUndefined(); expect(f.calls[0].headers.Urgency).toBe("normal");
    expect(f.calls[0].headers["Content-Encoding"]).toBe("aes128gcm"); expect(f.calls[0].headers.Authorization).toBe(f.calls[2].headers.Authorization);
    expect(data(f).queue).toEqual([]);
  });
  it("honors preferences and never pushes historical pending requests merely on subscription", async () => {
    vi.useFakeTimers(); const f = await fixture(); f.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval });
    await subscription(f, "PUT", { ...f.sub.params, notifications: { approval: false, input: true, turnCompleted: false } }); await notify();
    expect(f.calls).toHaveLength(0); ended(f); await notify(); expect(f.calls).toHaveLength(0);
    f.service.emit({ jsonrpc: "2.0", id: 72, method: "input.request", params: input }); await notify(); expect(f.calls).toHaveLength(1);
    expect(decode(f, f.calls[0]).kind).toBe("input");
  });
  it("cancels pending/retrying decisions when answered or the service disconnects", async () => {
    vi.useFakeTimers(); const f = await fixture(async () => ({ status: 429, retryAfter: "60" })); await subscription(f, "PUT", f.sub.params);
    f.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval }); await notify(); expect(data(f).queue).toHaveLength(1);
    f.service.bridge.respond(71, {}); expect(data(f).queue).toEqual([]); await vi.advanceTimersByTimeAsync(60000); expect(f.calls).toHaveLength(1);
    f.service.emit({ jsonrpc: "2.0", id: 72, method: "input.request", params: input }); await notify();
    await f.service.bridge.disconnect(); expect(data(f).queue).toEqual([]);
  });
  it("aborts an in-flight sender on device revocation before it can submit after a yielded resolution", async () => {
    vi.useFakeTimers(); let attempt: PushAttempt | undefined;
    const f = await fixture((value) => { attempt = value; return new Promise<PushResult>((_resolve, reject) => value.signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true })); });
    await subscription(f, "PUT", f.sub.params); ended(f); await notify(); expect(attempt).toBeDefined();
    await f.gateway.revokeDevice(f.device.id); expect(attempt!.signal.aborted).toBe(true); expect(() => attempt!.guard()).toThrow(); expect(data(f).queue).toEqual([]);
  });
  it("invalidates queued and in-flight sends when a device replaces its subscription", async () => {
    vi.useFakeTimers(); const f = await fixture((value) => new Promise<PushResult>((_resolve, reject) => value.signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true })));
    await subscription(f, "PUT", f.sub.params); ended(f); await notify(); const previous = f.calls[0], replacement = pushSubscription();
    await subscription(f, "PUT", replacement.params); expect(previous.signal.aborted).toBe(true); expect(() => previous.guard()).toThrow(); expect(data(f).queue).toEqual([]);
    ended(f, "new", 2); await notify(); expect(f.calls).toHaveLength(2);
    expect(JSON.parse(decryptPush(f.calls[1].body, replacement.receiver, replacement.auth).toString()).turnId).toBe("new");
  });
  it("bounds the durable queue to 64 entries per device and permits only one in-flight send per device", async () => {
    vi.useFakeTimers(); const f = await fixture((value) => new Promise<PushResult>((_resolve, reject) => value.signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true })));
    await subscription(f, "PUT", f.sub.params);
    for (let i = 1; i <= 65; i++) ended(f, `turn-${i}`, i);
    await notify(); expect(data(f).queue).toHaveLength(64); expect(f.calls).toHaveLength(1); expect(f.gateway.getStatus().push!.lastError).toContain("full");
  });
  it("retries transient responses at most three times with stable IDs/tags and fresh encryption", async () => {
    vi.useFakeTimers(); const f = await fixture(async () => ({ status: 429, retryAfter: "2" })); await subscription(f, "PUT", f.sub.params); ended(f); await notify();
    await vi.advanceTimersByTimeAsync(1999); expect(f.calls).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(4000); expect(f.calls).toHaveLength(3);
    await vi.advanceTimersByTimeAsync(16000); expect(f.calls).toHaveLength(4);
    await vi.advanceTimersByTimeAsync(60000); expect(f.calls).toHaveLength(4); expect(data(f).queue).toEqual([]);
    const payloads = f.calls.map((attempt) => decode(f, attempt)); expect(payloads.every((p) => p.eventId === payloads[0].eventId && p.tag === payloads[0].tag)).toBe(true);
    expect(f.calls[0].body.equals(f.calls[1].body)).toBe(false);
  });
  it.each([404, 410])("removes an invalid subscription on provider status %i", async (status) => {
    vi.useFakeTimers(); const f = await fixture(async () => ({ status })); await subscription(f, "PUT", f.sub.params); ended(f); await notify();
    expect(data(f).subscriptions).toEqual([]); expect(f.gateway.getStatus().devices[0].pushSubscribed).toBe(false);
  });
  it.each([400, 401, 403, 302])("suspends retries for provider status %i and reports only a safe diagnostic", async (status) => {
    vi.useFakeTimers(); const f = await fixture(async () => ({ status })); await subscription(f, "PUT", f.sub.params); ended(f); await notify();
    ended(f, "other", 2); await vi.advanceTimersByTimeAsync(60000); expect(f.calls).toHaveLength(1);
    expect(f.gateway.getStatus().push!.lastError).toContain(String(status)); expect(JSON.stringify(f.gateway.getStatus())).not.toContain("web.push.apple.com");
  });
  it("retains completion retry/dedup and the JWT across restart without rotating the application key", async () => {
    vi.useFakeTimers(); const f = await fixture(async () => ({ status: 429, retryAfter: "2" })); await subscription(f, "PUT", f.sub.params); ended(f); await notify();
    const payload = decode(f, f.calls[0]), key = f.gateway.getStatus().push!.applicationServerKey, authorization = f.calls[0].headers.Authorization;
    await f.gateway.stop(); const resumed: PushAttempt[] = [];
    const gateway = new PhoneGateway({ directory: join(f.root, "phone"), staticRoot: join(f.root, "dist", "phone"), bridge: f.service.bridge,
      encryption: f.encryption, pushSender: async (attempt) => { resumed.push(attempt); return { status: 202 }; },
      service: () => ({ connected: f.service.bridge.connectionId !== null, connectionId: f.service.bridge.connectionId }) });
    closers.unshift(() => gateway.stop()); await gateway.restore(); expect(gateway.getStatus().push!.applicationServerKey).toBe(key);
    await vi.advanceTimersByTimeAsync(2000); expect(resumed).toHaveLength(1); expect(decode(f, resumed[0]).eventId).toBe(payload.eventId); expect(resumed[0].headers.Authorization).toBe(authorization);
    ended(f, "turn", 2); await notify(); expect(resumed).toHaveLength(1);
  });
});
