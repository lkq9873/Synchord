import { randomUUID } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer, request as httpRequest, type IncomingHttpHeaders, type Server } from "node:http";
import { createConnection } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import type { PhoneLocalStatus, PhonePairResponse, PhoneServiceState } from "../../../src/phoneContract";
import { RELAY_ORIGIN } from "./http";
import { PhoneGateway } from "./gateway";
import { phoneCommand } from "./commands";

const ORIGIN = "https://phone-test.example.ts.net";
const folders: string[] = [];
const gateways: PhoneGateway[] = [];
const servers: Server[] = [];
afterEach(async () => {
  for (const gateway of gateways.splice(0)) await gateway.stop();
  for (const server of servers.splice(0)) await new Promise<void>((resolve) => { server.close(() => resolve()); server.closeAllConnections(); });
  for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true });
});

interface Reply { status: number; headers: IncomingHttpHeaders; text: string; json: any }
interface Fixture {
  gateway: PhoneGateway; root: string; directory: string; staticRoot: string; port: number;
  statuses: PhoneLocalStatus[]; service: PhoneServiceState;
}

async function availablePort(): Promise<number> {
  const server = createServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = (server.address() as { port: number }).port;
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return port;
}

async function fixture(options: { start?: boolean; now?: () => number; testMode?: boolean } = {}): Promise<Fixture> {
  const root = mkdtempSync(join(tmpdir(), "synchord-phone-"));
  folders.push(root);
  const directory = join(root, "profile", "phone");
  const staticRoot = join(root, "dist", "phone");
  const port = await availablePort();
  const statuses: PhoneLocalStatus[] = [];
  const service: PhoneServiceState = { connected: false, connectionId: null };
  const gateway = new PhoneGateway({ directory, staticRoot, service: () => ({ ...service }), status: (value) => statuses.push(value), ...options });
  gateways.push(gateway);
  if (options.start !== false) await gateway.configure({ enabled: true, port, publicOrigin: ORIGIN });
  return { gateway, root, directory, staticRoot, port, statuses, service };
}

function request(f: Fixture, path: string, options: {
  method?: string; token?: string; body?: unknown; rawBody?: Buffer | string;
  headers?: Record<string, string | undefined>; chunks?: string[];
} = {}): Promise<Reply> {
  return new Promise((resolve, reject) => {
    const method = options.method ?? "GET";
    const headers: Record<string, string> = { Host: `127.0.0.1:${f.port}` };
    if (method !== "GET" && method !== "HEAD") headers.Origin = ORIGIN;
    if (options.token) headers.Authorization = `Bearer ${options.token}`;
    if (options.body !== undefined || options.rawBody !== undefined || options.chunks) headers["Content-Type"] = "application/json";
    for (const [name, value] of Object.entries(options.headers ?? {})) {
      if (value === undefined) delete headers[name];
      else headers[name] = value;
    }
    const req = httpRequest({ hostname: "127.0.0.1", port: f.port, path, method, headers, agent: false }, (response) => {
      const chunks: Buffer[] = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () => {
        const text = Buffer.concat(chunks).toString("utf8");
        let json;
        try { json = JSON.parse(text); } catch { /* Static HTML / HEAD. */ }
        resolve({ status: response.statusCode!, headers: response.headers, text, json });
      });
      response.on("error", reject);
    });
    req.on("error", reject);
    if (options.chunks) {
      for (const chunk of options.chunks) req.write(chunk);
      req.end();
    } else req.end(options.rawBody ?? (options.body !== undefined ? JSON.stringify(options.body) : undefined));
  });
}

async function pair(f: Fixture, name = "Test iPhone"): Promise<PhonePairResponse> {
  const { code } = await f.gateway.createPairingCode();
  const result = await request(f, "/phone/api/v1/pair", { method: "POST", body: { code, name } });
  expect(result.status).toBe(201);
  return result.json;
}

describe("the loopback phone gateway lifecycle", () => {
  it("defaults off, reports honest capability/diagnostic state, and needs local configuration to pair", async () => {
    const f = await fixture({ start: false });
    expect(f.gateway.getStatus()).toMatchObject({
      enabled: false, listening: false, port: 8787, publicOrigin: null, pageUrl: null,
      connected: false, features: ["pairing"], devices: [], tailscale: { state: "unknown", serveConfigured: null },
    });
    await expect(f.gateway.createPairingCode()).rejects.toThrow(/Turn on phone access/);
    expect((await f.gateway.restore()).listening).toBe(false);
    await f.gateway.configure({ enabled: true, port: f.port });
    await expect(f.gateway.createPairingCode()).rejects.toThrow(/connect the relay before pairing/);
  });

  it("restores devices/configuration without re-pairing, with a stable profile and new gateway boot", async () => {
    const f = await fixture();
    const { token, device, serverId } = await pair(f);
    const previous = await request(f, "/phone/api/v1/bootstrap", { token });
    const pending = await f.gateway.createPairingCode();
    await f.gateway.stop();
    const gateway = new PhoneGateway({ directory: f.directory, staticRoot: f.staticRoot, service: () => f.service });
    gateways.push(gateway);
    f.gateway = gateway;
    expect((await gateway.restore()).listening).toBe(true);
    const next = await request(f, "/phone/api/v1/bootstrap", { token });
    expect(next.status).toBe(200);
    expect(next.json.serverId).toBe(serverId);
    expect(next.json.device).toEqual(device);
    expect(next.json.bootId).not.toBe(previous.json.bootId);
    expect(next.json.features).toEqual(["pairing"]);
    expect(next.json.push).toMatchObject({ available: false });
    expect((await request(f, "/phone/api/v1/pair", { method: "POST", body: { code: pending.code, name: "Retry" } })).status).toBe(401);
  });

  it("keeps the old listener/configuration and code when a new port is occupied", async () => {
    const f = await fixture();
    const code = await f.gateway.createPairingCode();
    const occupied = createServer();
    servers.push(occupied);
    await new Promise<void>((resolve) => occupied.listen(0, "127.0.0.1", resolve));
    const port = (occupied.address() as { port: number }).port;
    await expect(f.gateway.configure({ port })).rejects.toThrow(/already in use/);
    expect(f.gateway.getStatus()).toMatchObject({ listening: true, port: f.port, publicOrigin: ORIGIN, error: expect.stringMatching(/already in use/) });
    expect((await request(f, "/phone/" )).status).toBe(200);
    expect((await request(f, "/phone/api/v1/pair", { method: "POST", body: { code: code.code, name: "Test" } })).status).toBe(201);
  });

  it("moves a listener deliberately, disables it, invalidates codes, and keeps paired devices", async () => {
    const f = await fixture();
    const { token } = await pair(f);
    const oldCode = await f.gateway.createPairingCode();
    const newPort = await availablePort();
    await f.gateway.configure({ port: newPort });
    await expect(request(f, "/phone/" )).rejects.toThrow();
    f.port = newPort;
    expect((await request(f, "/phone/api/v1/bootstrap", { token })).status).toBe(200);
    expect((await request(f, "/phone/api/v1/pair", { method: "POST", body: { code: oldCode.code, name: "Test" } })).status).toBe(401);
    await f.gateway.configure({ enabled: false });
    expect(f.gateway.getStatus()).toMatchObject({ enabled: false, listening: false, devices: [expect.any(Object)] });
    await expect(request(f, "/phone/" )).rejects.toThrow();
    await f.gateway.configure({ enabled: true });
    expect((await request(f, "/phone/api/v1/bootstrap", { token })).status).toBe(200);
  });

  it("reports the existing service generation without connecting or exposing session/settings data", async () => {
    const f = await fixture();
    const { token } = await pair(f);
    f.service.connected = true;
    f.service.connectionId = randomUUID();
    f.gateway.serviceChanged();
    expect(f.statuses.at(-1)?.connected).toBe(true);
    const result = await request(f, "/phone/api/v1/bootstrap", { token });
    expect(result.json.service).toEqual(f.service);
    expect(result.json).not.toHaveProperty("sessions");
    expect(result.json).not.toHaveProperty("settings");
  });
});

describe("pairing and persistent device authorization", () => {
  it("issues a one-use code/fragment link, accepts case/hyphens, and stores only a token digest", async () => {
    const f = await fixture();
    const code = await f.gateway.createPairingCode();
    expect(code.code).toMatch(/^[0-9A-HJKMNP-TV-Z]{12}$/);
    expect(code.url).toBe(`${ORIGIN}/phone/#pair=${code.code}`);
    const typed = code.code.toLowerCase().match(/.{4}/g)!.join("-");
    const result = await request(f, "/phone/api/v1/pair", { method: "POST", body: { code: typed, name: "My iPhone" } });
    expect(result.status).toBe(201);
    expect(result.json.token).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(result.json.device).not.toHaveProperty("tokenDigest");
    const saved = readFileSync(join(f.directory, "state.json"), "utf8");
    expect(saved).not.toContain(result.json.token);
    expect(saved).not.toContain(code.code);
    expect(JSON.parse(saved).devices[0].tokenDigest).toMatch(/^[0-9a-f]{64}$/);
    if (process.platform !== "win32") {
      expect(statSync(f.directory).mode & 0o777).toBe(0o700);
      expect(statSync(join(f.directory, "state.json")).mode & 0o777).toBe(0o600);
    }
    expect(f.statuses.at(-1)?.devices).toEqual([result.json.device]);
    expect(JSON.stringify(f.statuses)).not.toContain(result.json.token);
  });

  it("allows only one concurrent exchange and refuses retries without creating another device", async () => {
    const f = await fixture();
    const { code } = await f.gateway.createPairingCode();
    const replies = await Promise.all(Array.from({ length: 4 }, (_, n) => request(f, "/phone/api/v1/pair", { method: "POST", body: { code, name: `Phone ${n}` } })));
    expect(replies.map((reply) => reply.status).sort()).toEqual([201, 401, 401, 401]);
    expect(f.gateway.getStatus().devices).toHaveLength(1);
  });

  it("expires, replaces and cancels pairing codes without accepting lookalike characters", async () => {
    let now = 100_000;
    const f = await fixture({ now: () => now });
    const first = await f.gateway.createPairingCode();
    const second = await f.gateway.createPairingCode();
    const exchange = (code: string) => request(f, "/phone/api/v1/pair", { method: "POST", body: { code, name: "Test" } });
    expect((await exchange(first.code)).json.error.code).toBe("invalid_pairing_code");
    expect((await exchange(`I${second.code.slice(1)}`)).status).toBe(401);
    now = second.expiresAtUnixMs;
    expect((await exchange(second.code)).status).toBe(401);
    const third = await f.gateway.createPairingCode();
    expect(await f.gateway.cancelPairingCode()).toEqual({ cancelled: true });
    expect(await f.gateway.cancelPairingCode()).toEqual({ cancelled: false });
    expect((await exchange(third.code)).status).toBe(401);
  });

  it("throttles failures globally across reissued codes and burns a code after thirty failures", async () => {
    let now = 100_000;
    const f = await fixture({ now: () => now });
    let code = await f.gateway.createPairingCode();
    const wrong = () => request(f, "/phone/api/v1/pair", { method: "POST", body: { code: "WRONG", name: "Test" } });
    for (let i = 0; i < 10; i += 1) expect((await wrong()).status).toBe(401);
    code = await f.gateway.createPairingCode();
    expect((await wrong()).status).toBe(429);
    for (let batch = 0; batch < 3; batch += 1) {
      now += 60_001;
      for (let i = 0; i < 10; i += 1) expect((await wrong()).status).toBe(401);
    }
    now += 60_001;
    expect((await request(f, "/phone/api/v1/pair", { method: "POST", body: { code: code.code, name: "Test" } })).status).toBe(401);
    const throttled = await wrong();
    expect(throttled.headers["cache-control"]).toBe("no-store");
  });

  it("caps devices and permits the same unconsumed code after a local revoke", async () => {
    const f = await fixture();
    const devices = [];
    for (let i = 0; i < 16; i += 1) devices.push((await pair(f, `Phone ${i}`)).device);
    const { code } = await f.gateway.createPairingCode();
    const exchange = () => request(f, "/phone/api/v1/pair", { method: "POST", body: { code, name: "New phone" } });
    expect((await exchange()).status).toBe(409);
    await f.gateway.revokeDevice(devices[0].id);
    expect((await exchange()).status).toBe(201);
    expect(f.gateway.getStatus().devices).toHaveLength(16);
  });

  it("revokes durably and idempotently, with no token validity after a restart", async () => {
    const f = await fixture();
    const { token, device } = await pair(f);
    expect((await request(f, "/phone/api/v1/bootstrap", { token })).status).toBe(200);
    await f.gateway.revokeDevice(device.id);
    await f.gateway.revokeDevice(device.id);
    expect((await request(f, "/phone/api/v1/bootstrap", { token })).status).toBe(401);
    await f.gateway.stop();
    f.gateway = new PhoneGateway({ directory: f.directory, staticRoot: f.staticRoot, service: () => f.service });
    gateways.push(f.gateway);
    await f.gateway.restore();
    expect((await request(f, "/phone/api/v1/bootstrap", { token })).status).toBe(401);
    expect(f.gateway.getStatus().devices).toEqual([]);
  });

  it("does not issue a token or consume the code when persistence fails", async () => {
    const f = await fixture();
    const path = join(f.directory, "state.json");
    const saved = readFileSync(path);
    rmSync(path);
    mkdirSync(path);
    const { code } = await f.gateway.createPairingCode();
    const exchange = () => request(f, "/phone/api/v1/pair", { method: "POST", body: { code, name: "Test" } });
    const failed = await exchange();
    expect(failed.status).toBe(500);
    expect(failed.json.error.code).toBe("storage_unavailable");
    expect(failed.text).not.toContain(f.root);
    expect(f.gateway.getStatus().devices).toEqual([]);
    expect(f.gateway.getStatus().error).toMatch(/storage is unavailable/);
    rmSync(path, { recursive: true });
    writeFileSync(path, saved);
    expect((await exchange()).status).toBe(201);
  });

  it("never reports a revoke or configuration change as saved when replacement fails", async () => {
    const f = await fixture();
    const { token, device } = await pair(f);
    const path = join(f.directory, "state.json");
    const saved = readFileSync(path);
    rmSync(path);
    mkdirSync(path);
    await expect(f.gateway.revokeDevice(device.id)).rejects.toThrow(/storage is unavailable/);
    await expect(f.gateway.configure({ enabled: false })).rejects.toThrow(/storage is unavailable/);
    expect(f.gateway.getStatus()).toMatchObject({ listening: true, enabled: true, devices: [device] });
    expect((await request(f, "/phone/api/v1/bootstrap", { token })).status).toBe(200);
    rmSync(path, { recursive: true });
    writeFileSync(path, saved);
    await f.gateway.revokeDevice(device.id);
    expect((await request(f, "/phone/api/v1/bootstrap", { token })).status).toBe(401);
  });

  it("persists a bounded last-seen update without leaking the digest", async () => {
    let now = 100_000;
    const f = await fixture({ now: () => now });
    const { token, device } = await pair(f);
    now += 60_000;
    const reply = await request(f, "/phone/api/v1/bootstrap", { token });
    expect(reply.json.device).toMatchObject({ id: device.id, lastSeenAtUnixMs: now });
    expect(reply.json.device).not.toHaveProperty("tokenDigest");
    expect(JSON.parse(readFileSync(join(f.directory, "state.json"), "utf8")).devices[0].lastSeenAtUnixMs).toBe(now);
  });

  it.each(["{bad json", '{"version":99}', '{"version":1,"devices":[]}'])("fails closed for unreadable auth state (%s)", async (bad) => {
    const f = await fixture({ start: false });
    const path = join(f.directory, "state.json");
    writeFileSync(path, bad);
    const broken = new PhoneGateway({ directory: f.directory, staticRoot: f.staticRoot, service: () => f.service });
    gateways.push(broken);
    expect((await broken.restore()).listening).toBe(false);
    expect(broken.getStatus()).toMatchObject({ serverId: "", features: [], error: expect.stringMatching(/storage is unavailable/) });
    await expect(broken.configure({ enabled: true, port: f.port, publicOrigin: ORIGIN })).rejects.toThrow(/storage is unavailable/);
    expect(readFileSync(path, "utf8")).toBe(bad);
  });
});

describe("HTTP policy and the closed RPC boundary", () => {
  it("requires the token, ignores cookies/Tailscale identity, and never reads a query token", async () => {
    const f = await fixture();
    const { token } = await pair(f);
    for (const headers of [{}, { Cookie: `token=${token}` }, { "Tailscale-User-Login": "user@example.test" }, { Authorization: "Bearer wrong" }]) {
      expect((await request(f, "/phone/api/v1/bootstrap", { headers })).status).toBe(401);
    }
    expect((await request(f, `/phone/api/v1/bootstrap?token=${token}`)).status).toBe(400);
    const good = await request(f, "/phone/api/v1/bootstrap", { token });
    expect(good.headers["cache-control"]).toBe("no-store");
    expect(good.headers["access-control-allow-origin"]).toBeUndefined();
    expect((await request(f, "/phone/api/v1/bootstrap", { token, headers: { Host: new URL(ORIGIN).host } })).status).toBe(200);
  });

  it.each([
    { Host: "evil.example" }, { Origin: "https://evil.example" }, { Origin: "null" }, { Origin: "" },
  ])("rejects a wrong authority or mutation origin (%j)", async (headers) => {
    const f = await fixture();
    const { code } = await f.gateway.createPairingCode();
    expect((await request(f, "/phone/api/v1/pair", { method: "POST", headers, body: { code, name: "Test" } })).status).toBe(403);
    expect(f.gateway.getStatus().devices).toEqual([]);
  });

  it("rejects a supplied foreign origin on authenticated reads and invalidates codes on origin changes", async () => {
    const f = await fixture();
    const { token } = await pair(f);
    expect((await request(f, "/phone/api/v1/bootstrap", { token, headers: { Origin: "https://evil.example" } })).status).toBe(403);
    const code = await f.gateway.createPairingCode();
    const next = "https://other.example.ts.net:8443";
    await f.gateway.configure({ publicOrigin: next });
    expect((await request(f, "/phone/api/v1/pair", { method: "POST", body: { code: code.code, name: "Test" } })).status).toBe(403);
    expect((await request(f, "/phone/api/v1/pair", { method: "POST", headers: { Origin: next }, body: { code: code.code, name: "Test" } })).status).toBe(401);
    expect((await request(f, "/phone/api/v1/bootstrap", { token })).status).toBe(200);
  });

  it.each([
    { code: "bad", name: "" }, { code: "bad", name: "a".repeat(81) }, { code: "bad", name: "line\nbreak" },
    { code: "bad", name: "\ud800" }, { code: "bad", name: "Test", enabled: true }, [1], null,
  ])("refuses malformed pairing bodies (%j)", async (body) => {
    const f = await fixture();
    expect((await request(f, "/phone/api/v1/pair", { method: "POST", body })).status).toBe(400);
  });

  it("bounds JSON bodies/encoding and content types, including chunked requests", async () => {
    const f = await fixture();
    for (const [rawBody, headers, status] of [
      ["not-json", {}, 400], ["{}", { "Content-Type": "text/plain" }, 415],
      [Buffer.from([0xff]), {}, 400], [" ".repeat(65_537), {}, 413],
    ] as const) {
      expect((await request(f, "/phone/api/v1/pair", { method: "POST", rawBody, headers })).status).toBe(status);
    }
    expect((await request(f, "/phone/api/v1/pair", { method: "POST", chunks: [" ".repeat(32_768), " ".repeat(32_769)] })).status).toBe(413);
  });

  it("denies every RPC family and unavailable route without changing paired devices", async () => {
    const f = await fixture();
    const { token } = await pair(f);
    const before = f.gateway.getStatus().devices;
    for (const method of ["turn.start", "turn.cancel", "approval.respond", "input.respond", "task.stop",
      "settings.update", "agent.login", "agent.update", "session.create", "project.add", "workspace.read", "git.commit", "browser.execute", "phoneRevokeDevice"]) {
      const reply = await request(f, "/phone/api/v1/rpc", { method: "POST", token, body: { jsonrpc: "2.0", id: randomUUID(), method, params: {} } });
      expect(reply.status).toBe(200);
      expect(reply.json.error.code).toBe(-32601);
    }
    for (const [path, method, body] of [["push-subscription", "PUT", {}], ["push-subscription", "DELETE", undefined]] as const) {
      expect((await request(f, `/phone/api/v1/${path}`, { method, token, body })).status).toBe(501);
    }
    expect((await request(f, "/phone/api/v1/revoke", { method: "POST", token, body: {} })).status).toBe(404);
    expect(f.gateway.getStatus().devices).toEqual(before);
  });

  it.each([
    { jsonrpc: "2.0", method: "turn.start", params: {} },
    { jsonrpc: "2.0", id: 1, method: "turn.start", params: {} },
    { jsonrpc: "2.0", id: randomUUID(), method: "turn.start", params: {}, allowReplacement: true }, [],
  ])("refuses RPC notifications, non-UUID ids, unknown fields and batches (%j)", async (body) => {
    const f = await fixture();
    const { token } = await pair(f);
    expect((await request(f, "/phone/api/v1/rpc", { method: "POST", token, body })).status).toBe(400);
  });

  it("rechecks revocation after an awaited body before dispatching", async () => {
    const f = await fixture();
    const { token, device } = await pair(f);
    let req!: ReturnType<typeof httpRequest>;
    const result = new Promise<number>((resolve, reject) => {
      req = httpRequest({ hostname: "127.0.0.1", port: f.port, path: "/phone/api/v1/rpc", method: "POST", headers: {
        Host: `127.0.0.1:${f.port}`, Origin: ORIGIN, Authorization: `Bearer ${token}`,
        "Content-Type": "application/json", Expect: "100-continue",
      } }, (response) => { response.resume(); response.on("end", () => resolve(response.statusCode!)); });
      req.on("error", reject);
    });
    const ready = new Promise<void>((resolve) => req.once("continue", resolve));
    req.flushHeaders();
    await ready;
    await f.gateway.revokeDevice(device.id);
    req.end(JSON.stringify({ jsonrpc: "2.0", id: randomUUID(), method: "turn.start", params: {} }));
    expect(await result).toBe(401);
  });

  it.each(["Authorization", "Origin"])("rejects ambiguous duplicate %s headers", async (header) => {
    const f = await fixture();
    const { token } = await pair(f);
    const text = await new Promise<string>((resolve, reject) => {
      const socket = createConnection({ host: "127.0.0.1", port: f.port });
      let result = "";
      socket.on("data", (chunk) => { result += chunk; });
      socket.on("end", () => resolve(result));
      socket.on("error", reject);
      const duplicate = header === "Origin" ? `Origin: ${ORIGIN}\r\nOrigin: ${ORIGIN}\r\n` : `Authorization: Bearer ${token}\r\n`;
      socket.on("connect", () => socket.write(`GET /phone/api/v1/bootstrap HTTP/1.1\r\nHost: 127.0.0.1:${f.port}\r\nAuthorization: Bearer ${token}\r\n${duplicate}Connection: close\r\n\r\n`));
    });
    expect(text).toMatch(/^HTTP\/1.1 400/);
    expect(text).not.toContain(token);
  });

  it("requires an Origin even for a correct pairing code and refuses WebSocket upgrades without a valid ticket", async () => {
    const f = await fixture();
    const { code } = await f.gateway.createPairingCode();
    const body = JSON.stringify({ code, name: "Test" });
    for (const [target, headers, expected] of [
      [`POST /phone/api/v1/pair`, `Content-Type: application/json\r\nContent-Length: ${Buffer.byteLength(body)}\r\n`, 403],
      ["GET /phone/api/v1/ws", `Origin: ${ORIGIN}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n`, 400],
    ] as const) {
      const text = await new Promise<string>((resolve, reject) => {
        const socket = createConnection({ host: "127.0.0.1", port: f.port });
        let reply = "";
        socket.on("data", (chunk) => { reply += chunk; });
        socket.on("end", () => resolve(reply));
        socket.on("error", reject);
        socket.on("connect", () => socket.write(`${target} HTTP/1.1\r\nHost: 127.0.0.1:${f.port}\r\n${headers}Connection: close\r\n\r\n${target.startsWith("POST") ? body : ""}`));
      });
      expect(text).toMatch(new RegExp(`^HTTP/1.1 ${expected}`));
      expect(text).not.toContain(code);
    }
    expect(f.gateway.getStatus().devices).toEqual([]);
  });

  it("takes the relay tunnel's requests only while it runs, only on loopback, and keeps a ticket to its way", async () => {
    const f = await fixture();
    const { token } = await pair(f);
    const relay = { Origin: RELAY_ORIGIN };
    const bootstrap = () => request(f, "/phone/api/v1/bootstrap", { token, headers: relay });
    // No tunnel, no way in by its name.
    expect((await bootstrap()).status).toBe(403);
    f.gateway.setRelayActive(true);
    expect((await bootstrap()).status).toBe(200);
    expect((await request(f, "/phone/api/v1/bootstrap", { token, headers: { ...relay, Host: "laptop.example.ts.net" } })).status).toBe(403);
    expect((await request(f, "/phone/api/v1/ws-ticket", { method: "POST", token, body: {}, headers: relay })).status).toBe(201);
    // The device token still decides.
    expect((await request(f, "/phone/api/v1/bootstrap", { token: "x".repeat(43), headers: relay })).status).toBe(401);

    const upgrade = (ticket: string, origin: string) => new Promise<string>((resolve, reject) => {
      const socket = createConnection({ host: "127.0.0.1", port: f.port });
      let reply = "";
      socket.on("data", (chunk) => { reply += chunk; if (reply.includes("\r\n\r\n")) { socket.destroy(); resolve(reply); } });
      socket.on("end", () => resolve(reply));
      socket.on("error", reject);
      socket.on("connect", () => socket.write(`GET /phone/api/v1/ws HTTP/1.1\r\nHost: 127.0.0.1:${f.port}\r\nOrigin: ${origin}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Protocol: synchord.phone.v1, auth.${ticket}\r\n\r\n`));
    });
    const ticket = async (headers: Record<string, string>) => (await request(f, "/phone/api/v1/ws-ticket", { method: "POST", token, body: {}, headers })).json.ticket as string;
    // A ticket asked for through the relay opens a socket through it, and not at the public origin; and the other way round.
    expect(await upgrade(await ticket(relay), RELAY_ORIGIN)).toMatch(/^HTTP\/1.1 101/);
    expect(await upgrade(await ticket(relay), ORIGIN)).toMatch(/^HTTP\/1.1 401/);
    expect(await upgrade(await ticket({ Origin: ORIGIN }), RELAY_ORIGIN)).toMatch(/^HTTP\/1.1 401/);
    expect(await upgrade(await ticket({ Origin: ORIGIN }), ORIGIN)).toMatch(/^HTTP\/1.1 101/);
    // Down again, its name opens nothing.
    f.gateway.setRelayActive(false);
    expect((await bootstrap()).status).toBe(403);
  });

  it("accepts HTTP loopback origins only in explicit test mode", async () => {
    const f = await fixture({ start: false });
    const origin = `http://127.0.0.1:${f.port}`;
    await expect(f.gateway.configure({ publicOrigin: origin })).rejects.toThrow(/invalid/);
    const development = await fixture({ start: false, testMode: true });
    const localOrigin = `http://127.0.0.1:${development.port}`;
    await development.gateway.configure({ enabled: true, port: development.port, publicOrigin: localOrigin });
    const code = await development.gateway.createPairingCode();
    expect((await request(development, "/phone/api/v1/pair", { method: "POST", headers: { Origin: localOrigin }, body: { code: code.code, name: "Test" } })).status).toBe(201);
  });

  it("keeps all local administrative commands behind strict payload validators", async () => {
    const f = await fixture({ start: false });
    for (const payload of [{ enabled: "yes" }, { port: 0 }, { port: 65536 }, { publicOrigin: "http://host.ts.net" },
      { publicOrigin: "https://evil.example" }, { publicOrigin: `${ORIGIN}/phone/` }, { publicOrigin: `${ORIGIN}?x=1` },
      { publicOrigin: "https://user:password@host.ts.net" }, { publicOrigin: "https://host.ts.net.evil.example" }, { path: "/" }]) {
      await expect(phoneCommand(f.gateway, "phoneConfigure", payload)).rejects.toThrow(/invalid/);
    }
    await expect(phoneCommand(f.gateway, "phoneGetStatus", { token: "secret" })).rejects.toThrow(/invalid/);
    await expect(phoneCommand(f.gateway, "phoneRevokeDevice", { deviceId: "bad" })).rejects.toThrow(/invalid/);
    expect(await phoneCommand(f.gateway, "phoneGetStatus", {})).toMatchObject({ enabled: false });
  });
});

describe("phone static hosting", () => {
  it("serves an inert placeholder and redirects without exposing desktop pages", async () => {
    const f = await fixture();
    const page = await request(f, "/phone/" );
    expect(page.status).toBe(200);
    expect(page.text).toContain("phone UI is not installed");
    expect(page.text).not.toContain("<script");
    expect(page.headers["content-security-policy"]).toContain("frame-ancestors 'none'");
    expect(page.headers["x-content-type-options"]).toBe("nosniff");
    expect(page.headers["referrer-policy"]).toBe("no-referrer");
    expect((await request(f, "/phone/", { method: "HEAD" })).text).toBe("");
    for (const path of ["/", "/phone"]) expect((await request(f, path)).headers.location).toBe("/phone/");
    for (const path of ["/index.html", "/phone/missing", "/phone/sw.js", "/phone/api/v1/bootstrap"]) {
      expect((await request(f, path)).status).toBe(path.endsWith("bootstrap") ? 401 : 404);
    }
  });

  it("serves the delivered bundle with worker scope, MIME and cache policy; missing files stay missing", async () => {
    const f = await fixture();
    mkdirSync(join(f.staticRoot, "assets"), { recursive: true });
    writeFileSync(join(f.staticRoot, "index.html"), "<html>Delivered phone</html>");
    writeFileSync(join(f.staticRoot, "sw.js"), "self.addEventListener('fetch', () => {});");
    writeFileSync(join(f.staticRoot, "manifest.webmanifest"), '{"scope":"/phone/"}');
    writeFileSync(join(f.staticRoot, "assets", "app.abcdef012345.js"), "export {};");
    expect((await request(f, "/phone/" )).text).toContain("Delivered phone");
    const worker = await request(f, "/phone/sw.js");
    expect(worker.headers["content-type"]).toBe("text/javascript; charset=utf-8");
    expect(worker.headers["service-worker-allowed"]).toBe("/phone/");
    expect(worker.headers["cache-control"]).toBe("no-cache");
    expect((await request(f, "/phone/manifest.webmanifest")).headers["content-type"]).toContain("application/manifest+json");
    expect((await request(f, "/phone/assets/app.abcdef012345.js")).headers["cache-control"]).toContain("immutable");
    expect((await request(f, "/phone/unknown" )).status).toBe(404);
    rmSync(join(f.staticRoot, "index.html"));
    expect((await request(f, "/phone/" )).status).toBe(404);
  });

  it("sends a page it does not have back to the phone page, and keeps missing files missing", async () => {
    const f = await fixture();
    mkdirSync(f.staticRoot, { recursive: true });
    writeFileSync(join(f.staticRoot, "index.html"), "<html>Delivered phone</html>");
    for (const path of ["/phone/docs/PHONE.md", "/home/you/notes/run.py"]) {
      for (const headers of [{ "Sec-Fetch-Mode": "navigate" }, { Accept: "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8" }]) {
        const page = await request(f, path, { headers });
        expect(page.status).toBe(302);
        expect(page.headers.location).toBe("/phone/");
      }
      expect((await request(f, path, { headers: { "Sec-Fetch-Mode": "cors", Accept: "text/html" } })).status).toBe(404);
      expect((await request(f, path)).status).toBe(404);
    }
    // The API answers for itself, page or not.
    expect((await request(f, "/phone/api/v1/bootstrap", { headers: { "Sec-Fetch-Mode": "navigate" } })).status).toBe(401);
  });

  it("gives the page asked for with a code a manifest link that carries it", async () => {
    const f = await fixture();
    mkdirSync(f.staticRoot, { recursive: true });
    writeFileSync(join(f.staticRoot, "index.html"), '<html><head><link rel="manifest" href="/phone/manifest.webmanifest" /></head></html>');
    const carried = await request(f, "/phone/?pair=K7QM2X9TR4WD");
    expect(carried.text).toBe('<html><head><link rel="manifest" href="/phone/manifest.webmanifest?pair=K7QM2X9TR4WD" /></head></html>');
    expect(carried.headers["cache-control"]).toBe("no-store");
    expect(Number(carried.headers["content-length"])).toBe(Buffer.byteLength(carried.text));
    expect((await request(f, "/phone/?pair=K7QM2X9TR4WD", { method: "HEAD" })).headers["content-length"]).toBe(carried.headers["content-length"]);
    for (const query of ["", "?pair=k7qm2x9tr4wd", "?pair=K7QM2X9TR4WD&x=1", "?other=1"]) {
      const plain = await request(f, `/phone/${query}`);
      expect(plain.text).toContain('href="/phone/manifest.webmanifest"');
      expect(plain.headers["cache-control"]).toBe("no-cache");
    }
  });

  it("hands a pairing code to the Home Screen app's start page, and copies nothing else", async () => {
    const f = await fixture();
    mkdirSync(f.staticRoot, { recursive: true });
    writeFileSync(join(f.staticRoot, "manifest.webmanifest"), '{"id":"/phone/","start_url":"/phone/","scope":"/phone/"}');
    const carried = await request(f, "/phone/manifest.webmanifest?pair=K7QM2X9TR4WD");
    expect(carried.json).toEqual({ id: "/phone/", start_url: "/phone/#pair=K7QM2X9TR4WD", scope: "/phone/" });
    expect(carried.headers["cache-control"]).toBe("no-store");
    expect(carried.headers["content-type"]).toContain("application/manifest+json");
    expect(Number(carried.headers["content-length"])).toBe(Buffer.byteLength(carried.text));
    const head = await request(f, "/phone/manifest.webmanifest?pair=K7QM2X9TR4WD", { method: "HEAD" });
    expect(head.headers["content-length"]).toBe(carried.headers["content-length"]);
    // Anything but a well-formed code gets the plain manifest; no code is checked against the one issued.
    for (const query of ["?pair=K7QM2X9TR4W", "?pair=k7qm2x9tr4wd", "?pair=K7QM2X9TR4WU", "?pair=K7QM2X9TR4WD&x=1", "?other=1", ""]) {
      const plain = await request(f, `/phone/manifest.webmanifest${query}`);
      expect(plain.json.start_url).toBe("/phone/");
      expect(plain.headers["cache-control"]).toBe("no-cache");
    }
  });

  it.each(["/phone/../private.txt", "/phone/%2e%2e/private.txt", "/phone/assets%2fprivate.txt", "/phone/%5cprivate.txt",
    "/phone/%00", "/phone/%zz", "/phone/%252e%252e/private.txt", "/phone/index.html:private", "/phone/.private", "/phone/assets/"])("refuses traversal/foreign file paths (%s)", async (path) => {
    const f = await fixture();
    writeFileSync(join(f.root, "private.txt"), "must not be served");
    const reply = await request(f, path);
    expect([400, 404]).toContain(reply.status);
    expect(reply.text).not.toContain("must not be served");
  });

  it("refuses directory junctions/symlinks within the bundle and a symlinked root", async () => {
    const f = await fixture();
    const outside = join(f.root, "outside");
    mkdirSync(outside);
    writeFileSync(join(outside, "index.html"), "must not be served");
    mkdirSync(f.staticRoot, { recursive: true });
    symlinkSync(outside, join(f.staticRoot, "linked"), process.platform === "win32" ? "junction" : "dir");
    expect((await request(f, "/phone/linked/index.html")).status).toBe(404);
    rmSync(f.staticRoot, { recursive: true });
    symlinkSync(outside, f.staticRoot, process.platform === "win32" ? "junction" : "dir");
    expect((await request(f, "/phone/" )).status).toBe(404);
  });
});
