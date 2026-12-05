import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it, vi } from "vitest";

vi.setConfig({ testTimeout: 20_000 });

import { Gateway, pairDevice } from "../../../../../packages/phone-client/gateway";
import { bodyFrames, decodeFrames, encodeFrames, type Frame } from "../../../../../packages/phone-client/relay/frames";
import { RELAY_LINK_ORIGIN, RelayLink } from "../../../../../packages/phone-client/relay/link";
import { phoneAccepts, phoneHello, roomKeys, type SealedChannel } from "../../../../../packages/phone-client/relay/sealing";
import { webRelayCrypto } from "../../../../../packages/phone-client/relay/webCrypto";
import { PhoneSocket } from "../../../../../packages/phone-client/socket";
import { PhoneGateway } from "../phone/gateway";
import { RelayTunnel, refusalDetail, type RelayKey } from "./tunnel";
import { StandInPhone, StandInRelay, until } from "./testRelay";

const crypto = webRelayCrypto();
const ORIGIN = "https://desktop.example.ts.net";
const RELAY = "https://synchord-relay.example.workers.dev";
const ROOM = "room-0123456789abcdefghij";
const secret = Uint8Array.from({ length: 32 }, (_, index) => index * 3);
const cleanups: (() => void | Promise<void>)[] = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0)) await cleanup(); });

async function port(): Promise<number> {
  return new Promise((resolve) => { const server = createServer(); server.listen(0, "127.0.0.1", () => { const { port } = server.address() as { port: number }; server.close(() => resolve(port)); }); });
}

/** A tunnel to a stand-in room, with the keys it knows (by default one phone's own: `secret`). */
async function setUp(keys: RelayKey[] = [{ kind: "device", deviceId: "phone-1", secret }], old = false, more: { hold?: boolean; keysMs?: number } = {}) {
  const root = mkdtempSync(join(tmpdir(), "synchord-relay-"));
  const gatewayPort = await port();
  const gateway = new PhoneGateway({ directory: join(root, "phone"), staticRoot: join(root, "static"), service: () => ({ connected: false, connectionId: null }) });
  await gateway.configure({ enabled: true, port: gatewayPort, publicOrigin: ORIGIN });
  let relay: StandInRelay | undefined;
  const states: string[] = [];
  const tunnel = new RelayTunnel({
    url: RELAY, room: ROOM, hostSecret: "h".repeat(43), keys: () => keys, crypto,
    port: () => gatewayPort, active: (active) => gateway.setRelayActive(active), status: (state) => states.push(state),
    connect: (url, protocols) => (relay = new StandInRelay(url, protocols, old, more.hold)),
    ...(more.keysMs ? { keysMs: more.keysMs } : {}),
  });
  cleanups.push(async () => { tunnel.stop(); await gateway.stop(); rmSync(root, { recursive: true, force: true }); });
  await tunnel.start();
  const room = await until(() => relay);
  room.open();
  if (!old && !more.hold) await until(() => (tunnel.keyed ? true : undefined));
  return { gateway, tunnel, room, states, keys };
}

/** A phone at the other end of the room, come with `key`: its handshake, its sealed requests, and what comes back. */
async function phone(room: StandInRelay, connection: number, key = secret) {
  const { tunnelKey, joinHash } = await roomKeys(crypto, key);
  room.text(JSON.stringify(room.old ? { t: "open", c: connection } : { t: "open", c: connection, k: joinHash }));
  const { hello, nonce } = phoneHello(crypto);
  room.binary(connection, hello);
  const welcome = await until(() => room.toPhone(connection)[0]);
  const channel: SealedChannel = await phoneAccepts(crypto, tunnelKey, nonce, welcome);
  let read = 1;
  const received: Frame[] = [];
  // One record after another: the channel opens them in their order only.
  let pumping: Promise<void> = Promise.resolve();
  const pump = () => (pumping = pumping.then(async () => { const records = room.toPhone(connection); while (read < records.length) received.push(...decodeFrames(await channel.open(records[read++]))); }));
  const send = async (frames: Frame[]) => room.binary(connection, await channel.seal(encodeFrames(frames)));
  const answer = async (stream: number) => {
    let response: Extract<Frame, { kind: "response" }> | undefined;
    const end = await until(() => { void pump(); return received.find((frame) => frame.stream === stream && (frame.kind === "end" || frame.kind === "reset")); });
    if (end.kind === "reset") return { reset: end.message };
    response = received.find((frame): frame is Extract<Frame, { kind: "response" }> => frame.kind === "response" && frame.stream === stream);
    const body = Buffer.concat(received.filter((frame): frame is Extract<Frame, { kind: "body" }> => frame.kind === "body" && frame.stream === stream).map((frame) => Buffer.from(frame.bytes)));
    return { status: response?.status, json: body.length ? JSON.parse(body.toString("utf8")) : undefined };
  };
  const call = async (stream: number, method: string, path: string, body?: unknown, token?: string) => {
    const bytes = body === undefined ? new Uint8Array(0) : new TextEncoder().encode(JSON.stringify(body));
    await send([{ kind: "request", stream, method, path, headers: { ...(body === undefined ? {} : { "content-type": "application/json" }), ...(token ? { authorization: `Bearer ${token}` } : {}) } }, ...bodyFrames(stream, bytes)]);
    return answer(stream);
  };
  return { channel, send, call, received, pump };
}

describe("the desktop's end of the relay", () => {
  it("dials the room with its secret, names its phones' keys once open, and says when it is up", async () => {
    const { room, states, tunnel } = await setUp();
    const { joinHash } = await roomKeys(crypto, secret);
    expect(room.url).toBe("wss://synchord-relay.example.workers.dev/v1/rooms/room-0123456789abcdefghij/host");
    expect(room.protocols).toEqual(["synchord-relay.v1", `auth.${"h".repeat(43)}`]);
    expect(room.sent).toContain(JSON.stringify({ t: "keys", keys: [{ h: joinHash, n: 4 }], legacy: false }));
    expect(tunnel.keyed).toBe(true);
    expect(states).toEqual(["connecting", "connected"]);
  });

  it("carries a phone's pairing, bootstrap and event socket to the gateway, sealed both ways", async () => {
    const { gateway, room } = await setUp();
    const device = await phone(room, 7);
    const { code } = await gateway.createPairingCode();
    const paired = await device.call(1, "POST", "/phone/api/v1/pair", { code, name: "Relay phone" });
    expect(paired.status).toBe(201);
    const token = paired.json.token as string;
    const bootstrap = await device.call(2, "GET", "/phone/api/v1/bootstrap", undefined, token);
    expect(bootstrap.status).toBe(200);
    expect(bootstrap.json.serverId).toEqual(expect.any(String));
    const ticket = await device.call(3, "POST", "/phone/api/v1/ws-ticket", {}, token);
    expect(ticket.status).toBe(201);
    await device.send([{ kind: "socket", stream: 4, path: "/phone/api/v1/ws", protocols: [ticket.json.protocol, `auth.${ticket.json.ticket}`] }]);
    const first = await until(() => { void device.pump(); return device.received.find((frame) => frame.stream === 4); });
    expect(first).toMatchObject({ kind: "socketOpen" });
    const hello = await until(() => { void device.pump(); return device.received.find((frame) => frame.kind === "text" && frame.stream === 4 && frame.text.includes("phone.hello")); });
    expect(hello).toBeTruthy();
    expect(device.received.some((frame) => frame.kind === "socketOpen" && frame.stream === 4 && frame.protocol === "synchord.phone.v1")).toBe(true);
    // What crossed the relay was sealed: no frame of it appears in the clear.
    const clear = room.sent.filter((item) => typeof item !== "string").map((item) => Buffer.from(item as Uint8Array).toString("latin1")).join("");
    expect(clear).not.toContain("phone.hello");
    expect(clear).not.toContain(token);
  });

  it("carries only the phone API, refuses a bad token as the gateway does, and lets go of a phone that breaks the seal", async () => {
    const { room } = await setUp();
    const device = await phone(room, 9);
    expect(await device.call(1, "GET", "/phone/", undefined)).toEqual({ reset: "Only the phone API crosses the relay." });
    expect((await device.call(2, "GET", "/phone/api/v1/bootstrap", undefined, "x".repeat(43))).status).toBe(401);
    const record = await device.channel.seal(encodeFrames([{ kind: "end", stream: 3 }]));
    record[record.length - 1] ^= 1;
    room.binary(9, record);
    await until(() => room.sent.find((item) => item === JSON.stringify({ t: "close", c: 9 })));
  });

  it("carries the phone's own pairing, gateway client and event socket unchanged, over one sealed connection", async () => {
    const { gateway, room } = await setUp();
    const joined: StandInPhone[] = [];
    const link = new RelayLink({ url: RELAY, room: ROOM, secret, crypto, connect: (url, protocols) => { const phone = room.join(url, protocols); joined.push(phone); return phone; } });
    cleanups.unshift(() => link.close());
    const { code } = await gateway.createPairingCode();
    const paired = await pairDevice(code, "Relay phone", link.fetch);
    const { joinToken } = await roomKeys(crypto, secret);
    expect(joined[0]).toMatchObject({ url: `wss://synchord-relay.example.workers.dev/v1/rooms/${ROOM}/phone`, protocols: ["synchord-relay.v1", `auth.${joinToken}`] });
    const client = new Gateway(paired.token, link.fetch);
    expect((await client.bootstrap()).serverId).toBe(paired.serverId);
    const statuses: string[] = [];
    const states: unknown[] = [];
    const socket = new PhoneSocket(client, { status: (status) => statuses.push(status), state: (state) => states.push(state), event: () => undefined, request: () => undefined, dismiss: () => undefined },
      link.makeSocket, RELAY_LINK_ORIGIN);
    cleanups.unshift(() => socket.stop());
    socket.start();
    await until(() => states[0]);
    expect(statuses).toContain("open");
    await expect(socket.watch([])).resolves.toMatchObject({ sessionIds: [] });
    expect(joined).toHaveLength(1);
    const clear = room.sent.filter((item) => typeof item !== "string").map((item) => Buffer.from(item as Uint8Array).toString("latin1")).join("");
    expect(clear).not.toContain(paired.token);
    // A gateway refusal arrives as the gateway's own answer.
    await expect(new Gateway("x".repeat(43), link.fetch).bootstrap()).rejects.toMatchObject({ status: 401, code: "unauthorized" });
  });

  it("begins again with a new hello when the desktop's connection to the room comes back", async () => {
    const { gateway, room } = await setUp();
    const joined: StandInPhone[] = [];
    const link = new RelayLink({ url: RELAY, room: ROOM, secret, crypto, connect: (url, protocols) => { const phone = room.join(url, protocols); joined.push(phone); return phone; } });
    cleanups.unshift(() => link.close());
    const { code } = await gateway.createPairingCode();
    const paired = await pairDevice(code, "Relay phone", link.fetch);
    // The desktop's socket to the room drops and the tunnel dials again: the room tells the phone.
    joined[0].onmessage?.({ data: JSON.stringify({ t: "host", online: false }) });
    await until(() => (joined[0].readyState === 3 ? true : undefined));
    expect((await new Gateway(paired.token, link.fetch).bootstrap()).serverId).toBe(paired.serverId);
    expect(joined).toHaveLength(2);
  });

  it("does not take a welcome sealed with another key, a room's refusal of a stranger, and says when the desktop is away", async () => {
    const { room } = await setUp();
    // The room lets in no key the desktop did not name.
    const stranger = new RelayLink({ url: RELAY, room: ROOM, secret: secret.map((byte) => byte ^ 0xff), crypto, connect: (url, protocols) => room.join(url, protocols) });
    cleanups.unshift(() => stranger.close());
    await expect(stranger.fetch("/phone/api/v1/bootstrap")).rejects.toThrow("Could not reach the relay.");
    // A phone let in that does not hold the key its welcome was sealed with takes nothing from it.
    const { hello, nonce } = phoneHello(crypto);
    const { tunnelKey } = await roomKeys(crypto, secret.map((byte) => byte ^ 0x0f));
    room.text(JSON.stringify({ t: "open", c: 41, k: (await roomKeys(crypto, secret)).joinHash }));
    room.binary(41, hello);
    const welcome = await until(() => room.toPhone(41)[0]);
    await expect(phoneAccepts(crypto, tunnelKey, nonce, welcome)).rejects.toThrow("The desktop did not prove the pairing key");
    room.readyState = 3;
    const away = new RelayLink({ url: RELAY, room: ROOM, secret, crypto, connect: (url, protocols) => room.join(url, protocols) });
    cleanups.unshift(() => away.close());
    await expect(away.fetch("/phone/api/v1/bootstrap")).rejects.toThrow("The desktop is not connected to the relay.");
    await expect(away.fetch("/phone/")).rejects.toThrow("outside the paired desktop gateway");
  });

  it("lets go of the room when nothing has been open for a while, and joins again when used", async () => {
    const { gateway, room } = await setUp();
    const joined: StandInPhone[] = [];
    const link = new RelayLink({ url: RELAY, room: ROOM, secret, crypto, idleMs: 50, connect: (url, protocols) => { const phone = room.join(url, protocols); joined.push(phone); return phone; } });
    cleanups.unshift(() => link.close());
    const { code } = await gateway.createPairingCode();
    const paired = await pairDevice(code, "Relay phone", link.fetch);
    await until(() => (joined[0].readyState === 3 ? true : undefined));
    expect((await new Gateway(paired.token, link.fetch).bootstrap()).serverId).toBe(paired.serverId);
    expect(joined).toHaveLength(2);
  });

  // One key for every phone, in every QR code, outlived a
  // revoked phone and a code that ran out. Each key now opens what it is for.
  it("answers each phone with the key it came with, which opens only what that key is for", async () => {
    const legacy = Uint8Array.from({ length: 32 }, (_, index) => 255 - index);
    const pairing = Uint8Array.from({ length: 32 }, (_, index) => (index * 7) & 255);
    const { gateway, room } = await setUp([{ kind: "legacy", secret: legacy }, { kind: "pairing", secret: pairing }, { kind: "device", deviceId: "phone-1", secret }]);
    expect(room.protocols).toContain(`join.${(await roomKeys(crypto, legacy)).joinHash}`);
    expect(room.named()?.map((key) => key.n)).toEqual([2, 2, 4]);
    // A pairing code's key: pairing, and the new phone's own key; nothing else, no event socket.
    const pairer = await phone(room, 21, pairing);
    const { code } = await gateway.createPairingCode();
    const paired = await pairer.call(1, "POST", "/phone/api/v1/pair", { code, name: "New phone" });
    expect(paired.status).toBe(201);
    const token = paired.json.token as string;
    expect(await pairer.call(2, "GET", "/phone/api/v1/bootstrap", undefined, token)).toEqual({ reset: "Synchord on this phone is too old: update the app, then pair it again." });
    // No relay set up on this gateway: it says so, rather than a key.
    expect((await pairer.call(3, "POST", "/phone/api/v1/relay-key", {}, token)).json).toMatchObject({ error: { code: "relay_not_set_up" } });
    await pairer.send([{ kind: "socket", stream: 4, path: "/phone/api/v1/ws", protocols: [] }]);
    expect(await until(() => { void pairer.pump(); return pairer.received.find((frame) => frame.stream === 4); })).toMatchObject({ kind: "close", code: 1008 });
    // The room's key from before: its bootstrap and its own key alone.
    const before = await phone(room, 22, legacy);
    expect((await before.call(1, "GET", "/phone/api/v1/bootstrap", undefined, token)).status).toBe(200);
    expect(await before.call(2, "POST", "/phone/api/v1/rpc", { method: "session.list", params: {} }, token)).toEqual({ reset: "Update Synchord on this phone: it still holds the relay key from before each phone had its own." });
    // A phone's own: everything.
    const own = await phone(room, 23);
    expect((await own.call(1, "POST", "/phone/api/v1/ws-ticket", {}, token)).status).toBe(201);
    // A key the desktop does not know: let go at once.
    room.text(JSON.stringify({ t: "open", c: 24, k: "x".repeat(43) }));
    await until(() => room.sent.find((item) => item === JSON.stringify({ t: "close", c: 24 })));
  });

  it("lets go of the phones of a key withdrawn, and tells the relay the keys that remain", async () => {
    const other = Uint8Array.from({ length: 32 }, (_, index) => index + 100);
    const { tunnel, room, keys } = await setUp([{ kind: "device", deviceId: "phone-1", secret }, { kind: "device", deviceId: "phone-2", secret: other }]);
    await phone(room, 31);
    await phone(room, 32, other);
    keys.splice(1, 1);
    await tunnel.refreshKeys();
    expect(room.sent).toContain(JSON.stringify({ t: "close", c: 32 }));
    expect(room.sent).not.toContain(JSON.stringify({ t: "close", c: 31 }));
    expect(room.named()).toEqual([{ h: (await roomKeys(crypto, secret)).joinHash, n: 4 }]);
    // Told once: the same keys again send nothing more.
    const told = room.sent.length;
    await tunnel.refreshKeys();
    expect(room.sent).toHaveLength(told);
  });

  // The deployed relay, 2026-11-15: the first answer to come back let every
  // keys message's wait go, so a key told after the connection's first could
  // be given out before the relay had it.
  it("waits for the relay's answer to its own keys, not to the first told", async () => {
    const other = Uint8Array.from({ length: 32 }, (_, index) => index + 100);
    const { tunnel, room, keys } = await setUp(undefined, false, { hold: true });
    await until(() => (room.keysTold() === 1 ? true : undefined));
    expect(tunnel.keyed).toBe(false);
    expect(tunnel.outdated).toBe(false);
    keys.push({ kind: "pairing", secret: other });
    let taken = false;
    const refreshed = tunnel.refreshKeys().then(() => { taken = true; });
    await until(() => (room.keysTold() === 2 ? true : undefined));
    // The answer to the keys told on connecting: the relay knows keys, not yet this one.
    room.answerKeys(1);
    await until(() => (tunnel.keyed ? true : undefined));
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(taken).toBe(false);
    room.answerKeys();
    await refreshed;
    expect(room.admits((await roomKeys(crypto, other)).joinHash)).toBe(true);
  });

  // A room set up again without the relay's deployment key was
  // refused before it opened, and the desktop said only "closed (1006)".
  it("asks the relay why it refused a room it never opened, and says so", async () => {
    const states: [string, string | undefined][] = [];
    const sockets: StandInRelay[] = [];
    const asked: string[][] = [];
    const tunnel = new RelayTunnel({
      url: RELAY, room: ROOM, hostSecret: "h".repeat(43), keys: () => [], crypto,
      port: () => undefined, active: () => undefined, status: (state, detail) => { states.push([state, detail]); },
      connect: (url, protocols) => { const room = new StandInRelay(url, protocols); sockets.push(room); return room; },
      refusal: async (_url, protocols) => { asked.push(protocols); return "This relay asks for its deployment key to set up a room"; },
    });
    cleanups.push(() => tunnel.stop());
    await tunnel.start();
    (await until(() => sockets[0])).close(1006, "");
    await until(() => states.find(([state, detail]) => state === "offline" && detail === "relay_claim_required"));
    expect(asked).toHaveLength(1);
    expect(asked[0]).toContain(`auth.${"h".repeat(43)}`);
    // One that opened and then went is not asked about.
    const second = await until(() => sockets[1], 4000);
    second.open();
    second.close(1006, "");
    await until(() => states.filter(([state]) => state === "offline").length >= 2 ? true : undefined);
    expect(asked).toHaveLength(1);
    expect(states.at(-1)).toEqual(["offline", "closed (1006)"]);
    expect(refusalDetail("This room belongs to another desktop")).toBe("relay_room_taken");
    expect(refusalDetail(undefined)).toBeUndefined();
  });

  it("takes a relay for one from before keys only once it leaves them unanswered", async () => {
    const { tunnel } = await setUp([{ kind: "legacy", secret }], true, { keysMs: 100 });
    expect(tunnel.outdated).toBe(false);
    await tunnel.settled();
    expect(tunnel.outdated).toBe(true);
    expect(tunnel.keyed).toBe(false);
  });

  it("with a relay from before keys, gives its phones, which hold the room's one key, everything as before", async () => {
    const { gateway, room, tunnel } = await setUp([{ kind: "legacy", secret }], true);
    expect(room.protocols).toContain(`join.${(await roomKeys(crypto, secret)).joinHash}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(tunnel.keyed).toBe(false);
    const device = await phone(room, 51);
    const { code } = await gateway.createPairingCode();
    const token = (await device.call(1, "POST", "/phone/api/v1/pair", { code, name: "Phone" })).json.token as string;
    expect((await device.call(2, "POST", "/phone/api/v1/ws-ticket", {}, token)).status).toBe(201);
  });

  it("stops the gateway taking the relay's requests when the room goes, and dials again", async () => {
    const { gateway, room, states } = await setUp();
    room.close(1006, "gone");
    expect(states.at(-1)).toBe("offline");
    // The gateway refuses the relay's origin now.
    expect((gateway as unknown as { relayRunning: boolean }).relayRunning).toBe(false);
  });
});
