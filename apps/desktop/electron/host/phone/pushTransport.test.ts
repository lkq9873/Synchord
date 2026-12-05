import { EventEmitter } from "node:events";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { sendWebPush, type PushAttempt } from "./pushTransport";

const network = vi.hoisted(() => ({ lookup: vi.fn(), request: vi.fn() }));
vi.mock("node:dns/promises", () => ({ lookup: network.lookup }));
vi.mock("node:https", () => ({ request: network.request }));
beforeEach(() => { vi.resetAllMocks(); network.lookup.mockResolvedValue([{ address: "17.1.2.3", family: 4 }]); });
afterEach(() => vi.restoreAllMocks());
const attempt = (): PushAttempt => ({ endpoint: "https://web.push.apple.com/fixture?opaque=fixture", body: Buffer.from("ciphertext"),
  signal: new AbortController().signal, expiresAt: 300000, now: () => 0, guard: vi.fn(), headers: { TTL: "300", Authorization: "fixture" } });

describe("Web Push HTTPS transport", () => {
  it("pins one checked public IP while retaining TLS verification, recalculates TTL, and does not follow redirects", async () => {
    const f = attempt(); let now = 0; f.now = () => now;
    network.lookup.mockImplementation(async () => { now = 5000; return [{ address: "17.1.2.3", family: 4 }]; });
    let options: any, submitted: Buffer | undefined;
    const response = { statusCode: 302, headers: { location: "http://127.0.0.1/secret", "retry-after": "2" }, destroy: vi.fn() };
    network.request.mockImplementation((opts, received) => {
      options = opts; const req = new EventEmitter(); Object.assign(req, { end(body: Buffer) { submitted = body; received(response); } }); return req;
    });
    expect(await sendWebPush(f)).toEqual({ status: 302, retryAfter: "2" });
    expect(options).toMatchObject({ hostname: "web.push.apple.com", servername: "web.push.apple.com", port: "443", method: "POST",
      path: "/fixture?opaque=fixture", family: 4, autoSelectFamily: false, agent: false, rejectUnauthorized: true,
      headers: { TTL: "295", "Content-Length": "10" } });
    const single = vi.fn(), all = vi.fn(); options.lookup("web.push.apple.com", {}, single); options.lookup("web.push.apple.com", { all: true }, all);
    expect(single).toHaveBeenCalledWith(null, "17.1.2.3", 4); expect(all).toHaveBeenCalledWith(null, [{ address: "17.1.2.3", family: 4 }]);
    expect(f.guard).toHaveBeenCalledOnce(); expect(submitted).toBe(f.body); expect(response.destroy).toHaveBeenCalledOnce(); expect(network.request).toHaveBeenCalledOnce();
  });
  it("rechecks a revoked authorization after DNS resolves and before opening HTTPS", async () => {
    const f = attempt(); f.guard = () => { throw new Error("revoked"); };
    await expect(sendWebPush(f)).rejects.toThrow("revoked"); expect(network.request).not.toHaveBeenCalled();
  });
  it("cancels pending DNS without opening HTTPS or following its late result", async () => {
    const f = attempt(), abort = new AbortController(); f.signal = abort.signal;
    let resolve: ((addresses: Array<{ address: string; family: number }>) => void) | undefined;
    network.lookup.mockImplementation(() => new Promise((done) => { resolve = done; }));
    const sent = sendWebPush(f); abort.abort(); await expect(sent).rejects.toThrow("cancelled");
    resolve!([{ address: "17.1.2.3", family: 4 }]); await Promise.resolve(); expect(network.request).not.toHaveBeenCalled();
  });
  it("rejects mixed/nonpublic DNS and an arbitrary endpoint before any socket opens", async () => {
    network.lookup.mockResolvedValue([{ address: "17.1.2.3", family: 4 }, { address: "10.0.0.1", family: 4 }]);
    await expect(sendWebPush(attempt())).rejects.toThrow("resolution"); expect(network.request).not.toHaveBeenCalled();
    network.lookup.mockClear(); await expect(sendWebPush({ ...attempt(), endpoint: "https://localhost/fixture" })).rejects.toThrow("endpoint");
    expect(network.lookup).not.toHaveBeenCalled();
  });
  it("does not copy socket error details or a subscription URL into the rejection", async () => {
    network.request.mockImplementation(() => {
      const req = new EventEmitter(); Object.assign(req, { end() { req.emit("error", new Error("Sensitive endpoint or provider response")); } }); return req;
    });
    await expect(sendWebPush(attempt())).rejects.toThrow(/^Push transport unavailable$/);
  });
});
