import { EventEmitter } from "node:events";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { sendGooglePush, type GooglePushRequest } from "./fcmTransport";
const network = vi.hoisted(() => ({ lookup: vi.fn(), request: vi.fn() }));
vi.mock("node:dns/promises", () => ({ lookup: network.lookup }));
vi.mock("node:https", () => ({ request: network.request }));
beforeEach(() => { vi.resetAllMocks(); network.lookup.mockResolvedValue([{ address: "8.8.8.8", family: 4 }]); });
afterEach(() => vi.restoreAllMocks());
const attempt = (): GooglePushRequest => ({ target: "fcm", projectId: "synchord-fixture", now: () => 0, expiresAt: 300000,
  signal: new AbortController().signal, guard: vi.fn(), content: () => ({ body: Buffer.from("{}"), authorization: "fixture-token" }) });
function response(status: number, body: string, headers: Record<string, string> = {}) {
  let options: any, sent: Buffer | undefined;
  const res = Object.assign(new EventEmitter(), { statusCode: status, headers, destroy: vi.fn() });
  network.request.mockImplementation((opts, receive) => {
    options = opts; const req = new EventEmitter(); Object.assign(req, { end(data: Buffer) {
      sent = data; receive(res); if (!res.destroy.mock.calls.length) { res.emit("data", Buffer.from(body)); res.emit("end"); }
    } }); return req;
  });
  return { res, options: () => options, sent: () => sent };
}
describe("FCM fixed-host HTTPS boundary", () => {
  it("pins public DNS and TLS identity, limits headers and admits only the fixed project route", async () => {
    const f = attempt(), r = response(200, '{"name":"fixture"}');
    expect(await sendGooglePush(f)).toEqual({ status: 200, body: { name: "fixture" } });
    expect(r.options()).toMatchObject({ hostname: "fcm.googleapis.com", servername: "fcm.googleapis.com", port: "443",
      path: "/v1/projects/synchord-fixture/messages:send", method: "POST", family: 4, agent: false, rejectUnauthorized: true,
      autoSelectFamily: false, headers: { "Content-Length": "2", Authorization: "Bearer fixture-token" } });
    const done = vi.fn(); r.options().lookup("fcm.googleapis.com", {}, done); expect(done).toHaveBeenCalledWith(null, "8.8.8.8", 4);
    expect(network.lookup).toHaveBeenCalledWith("fcm.googleapis.com", { all: true, verbatim: true }); expect(r.sent()!.toString()).toBe("{}");
    expect(f.guard).toHaveBeenCalledTimes(4);
  });
  it("uses the fixed OAuth host and refuses redirect destinations", async () => {
    const f = attempt(); f.target = "oauth"; f.content = () => ({ body: Buffer.from("assertion=fixture") });
    const r = response(307, "", { location: "http://127.0.0.1/private" });
    expect(await sendGooglePush(f)).toEqual({ status: 307, body: null });
    expect(r.options()).toMatchObject({ hostname: "oauth2.googleapis.com", path: "/token", headers: { "Content-Type": "application/x-www-form-urlencoded" } });
    expect(r.options().headers.Authorization).toBeUndefined(); expect(r.res.destroy).toHaveBeenCalledOnce(); expect(network.request).toHaveBeenCalledOnce();
  });
  it("cancels yielded DNS and rechecks expiry/revocation before any credential goes on the network", async () => {
    const f = attempt(), abort = new AbortController(); f.signal = abort.signal;
    let finish!: (value: unknown) => void;
    network.lookup.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const pending = sendGooglePush(f); abort.abort(); await expect(pending).rejects.toThrow("transport unavailable");
    finish([{ address: "8.8.8.8", family: 4 }]); await Promise.resolve(); expect(network.request).not.toHaveBeenCalled();
    network.lookup.mockResolvedValue([{ address: "8.8.8.8", family: 4 }]); let permitted = true; const g = attempt();
    g.guard = () => { if (!permitted) throw new Error("revoked"); };
    network.lookup.mockImplementation(async () => { permitted = false; return [{ address: "8.8.8.8", family: 4 }]; });
    await expect(sendGooglePush(g)).rejects.toThrow("revoked"); expect(network.request).not.toHaveBeenCalled();
  });
  it("rejects mixed/private DNS, URL-shaped projects, oversized bodies and unsafe authorization", async () => {
    network.lookup.mockResolvedValue([{ address: "8.8.8.8", family: 4 }, { address: "100.100.100.100", family: 4 }]);
    await expect(sendGooglePush(attempt())).rejects.toThrow("transport unavailable"); expect(network.request).not.toHaveBeenCalled();
    network.lookup.mockClear(); await expect(sendGooglePush({ ...attempt(), projectId: "../evil" })).rejects.toThrow(); expect(network.lookup).not.toHaveBeenCalled();
    network.lookup.mockResolvedValue([{ address: "8.8.8.8", family: 4 }]);
    await expect(sendGooglePush({ ...attempt(), content: () => ({ body: Buffer.alloc(16385) }) })).rejects.toThrow();
    await expect(sendGooglePush({ ...attempt(), content: () => ({ body: Buffer.from("{}"), authorization: "bad\nheader" }) })).rejects.toThrow();
    expect(network.request).not.toHaveBeenCalled();
  });
  it("checks expiry and calculates the payload after a delayed DNS response", async () => {
    let now = 0; const f = attempt(); f.now = () => now; let madeAt = -1;
    f.content = () => { madeAt = now; return { body: Buffer.from("{}") }; };
    network.lookup.mockImplementation(async () => { now = 5000; return [{ address: "8.8.8.8", family: 4 }]; });
    response(200, "{}"); await sendGooglePush(f); expect(madeAt).toBe(5000);
    now = 0; f.expiresAt = 1000; network.request.mockClear();
    await expect(sendGooglePush(f)).rejects.toThrow(); expect(network.request).not.toHaveBeenCalled();
  });
  it("bounds and parses provider JSON while removing socket/body error details", async () => {
    response(200, "invalid-json-private-response"); await expect(sendGooglePush(attempt())).rejects.toThrow(/^Android push transport unavailable$/);
    const r = response(200, "x".repeat(32769)); await expect(sendGooglePush(attempt())).rejects.toThrow(); expect(r.res.destroy).toHaveBeenCalled();
    network.request.mockImplementation(() => { const req = new EventEmitter(); Object.assign(req, { end() { req.emit("error", new Error("Sensitive credential socket details")); } }); return req; });
    await expect(sendGooglePush(attempt())).rejects.toThrow(/^Android push transport unavailable$/);
  });
});
