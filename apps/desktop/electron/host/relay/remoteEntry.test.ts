import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it, vi } from "vitest";

vi.setConfig({ testTimeout: 30_000 });

import { Gateway, GatewayError, pairDevice } from "../../../../../packages/phone-client/gateway";
import { decodeFrames, encodeFrames, type Frame } from "../../../../../packages/phone-client/relay/frames";
import { RELAY_LINK_ORIGIN, RelayLink } from "../../../../../packages/phone-client/relay/link";
import { base64urlBytes, readRelayPairingLink, type RelayPairing } from "../../../../../packages/phone-client/relay/pairingLink";
import { phoneAccepts, phoneHello, roomKeys } from "../../../../../packages/phone-client/relay/sealing";
import { webRelayCrypto } from "../../../../../packages/phone-client/relay/webCrypto";
import { PhoneSocket, type SocketHandlers, type SocketStatus } from "../../../../../packages/phone-client/socket";
import type { PhoneState } from "../../../src/phoneContract";
import { PhoneGateway, type PhoneGatewayOptions } from "../phone/gateway";
import { testEncryption } from "../phone/testPush";
import { RelayTunnel } from "./tunnel";
import { StandInRelay, until } from "./testRelay";

/*
 * The phone's way in, as a review proved it wrong and the fixes made it hold. Each test failed before
 * the fix of the finding it is named for (F2's and F6's whole fix came on
 * 2026-11-15; F4 is the relay's own, services/relay/test).
 */

const crypto = webRelayCrypto();
const RELAY = "https://synchord-relay.example.workers.dev";
const ROOM = "room-0123456789abcdefghij";
const secret = Uint8Array.from({ length: 32 }, (_, index) => index * 5 + 1);
const cleanups: (() => void | Promise<void>)[] = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0)) await cleanup(); });

async function freePort(): Promise<number> {
  return new Promise((resolve) => { const server = createServer(); server.listen(0, "127.0.0.1", () => { const { port } = server.address() as { port: number }; server.close(() => resolve(port)); }); });
}
const pause = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const quiet = (status: (status: SocketStatus) => void): SocketHandlers => ({ status, state() {}, event() {}, request() {}, dismiss() {} });

/**
 * A desktop as the person's is: an address phones reach it at directly (in
 * tests a loopback one stands for the Tailscale address) and a room on the
 * relay beside it. The relay's sockets are kept for the test.
 */
async function desktop() {
  const root = mkdtempSync(join(tmpdir(), "synchord-review1-"));
  const port = await freePort();
  const origin = `http://127.0.0.1:${port}`;
  const rooms: StandInRelay[] = [];
  const gateway = new PhoneGateway({
    directory: join(root, "phone"), staticRoot: join(root, "static"), service: () => ({ connected: false, connectionId: null }),
    encryption: testEncryption(), testMode: true,
    relayConnect: (url, protocols) => { const room = new StandInRelay(url, protocols); rooms.push(room); setTimeout(() => room.open(), 0); return room; },
  });
  cleanups.push(async () => { await gateway.stop(); rmSync(root, { recursive: true, force: true }); });
  await gateway.configure({ enabled: true, port, publicOrigin: origin });
  await gateway.setUpRelay({ url: RELAY });
  await until(() => (gateway.getStatus().relay.state === "connected" ? true : undefined));
  await until(() => ((gateway as unknown as { tunnel?: { tunnel: RelayTunnel } }).tunnel?.tunnel.keyed ? true : undefined));
  /** The phone page's requests, as a browser sends them from the desktop's own address. */
  const page: typeof fetch = (input, init) => fetch(`${origin}${String(input)}`, { ...init, headers: { ...(init?.headers as Record<string, string> | undefined), Origin: origin } });
  /** A phone's link to the room, with what a pairing link gave it. */
  const through = (link: Pick<RelayPairing, "relay" | "room" | "key">) => {
    const relay = new RelayLink({ url: link.relay, room: link.room, secret: base64urlBytes(link.key), crypto, connect: (url, protocols) => rooms.at(-1)!.join(url, protocols) });
    cleanups.unshift(() => relay.close());
    return relay;
  };
  return { gateway, rooms, origin, page, through };
}

/** The tunnel alone against a gateway, with the room's socket in the test's hands. */
async function tunnelled(options: Partial<PhoneGatewayOptions> = {}) {
  const root = mkdtempSync(join(tmpdir(), "synchord-review1-"));
  const port = await freePort();
  const gateway = new PhoneGateway({ directory: join(root, "phone"), staticRoot: join(root, "static"), service: () => ({ connected: false, connectionId: null }), ...options });
  await gateway.configure({ enabled: true, port, publicOrigin: "https://desktop.example.ts.net" });
  let relay: StandInRelay | undefined;
  const tunnel = new RelayTunnel({
    url: RELAY, room: ROOM, hostSecret: "h".repeat(43), keys: () => [{ kind: "device", deviceId: "phone-1", secret }], crypto,
    port: () => port, active: (active) => gateway.setRelayActive(active),
    connect: (url, protocols) => (relay = new StandInRelay(url, protocols)),
  });
  cleanups.push(async () => { tunnel.stop(); await gateway.stop(); rmSync(root, { recursive: true, force: true }); });
  await tunnel.start();
  const room = await until(() => relay);
  room.open();
  await until(() => (tunnel.keyed ? true : undefined));
  const link = new RelayLink({ url: RELAY, room: ROOM, secret, crypto, connect: (url, protocols) => room.join(url, protocols) });
  cleanups.unshift(() => link.close());
  return { gateway, tunnel, room, link };
}

/** A phone's end of the room driven frame by frame: its handshake, what it seals, and what comes back to it. */
async function byHand(room: StandInRelay, connection: number) {
  const { tunnelKey, joinHash } = await roomKeys(crypto, secret);
  room.text(JSON.stringify({ t: "open", c: connection, k: joinHash }));
  const { hello, nonce } = phoneHello(crypto);
  room.binary(connection, hello);
  const welcome = await until(() => room.toPhone(connection)[0]);
  const channel = await phoneAccepts(crypto, tunnelKey, nonce, welcome);
  let read = 1;
  const received: Frame[] = [];
  let pumping: Promise<void> = Promise.resolve();
  const pump = () => (pumping = pumping.then(async () => { const records = room.toPhone(connection); while (read < records.length) received.push(...decodeFrames(await channel.open(records[read++]))); }));
  const send = async (frames: Frame[]) => room.binary(connection, await channel.seal(encodeFrames(frames)));
  const heard = (wanted: (frame: Frame) => boolean, ms?: number) => until(() => { void pump(); return received.find(wanted); }, ms);
  return { send, heard };
}

describe("the phone's way in through the relay", () => {
  // F1. gateway.ts setRelayActive(false) used to reset every socket with 4403; now only what the relay carried ends.
  it("keeps a phone that came by the desktop's own address connected and paired when the relay drops", async () => {
    const { gateway, rooms, origin, page } = await desktop();
    const paired = await pairDevice((await gateway.createPairingCode()).code, "iPhone", page);
    const statuses: SocketStatus[] = [];
    const closes: number[] = [];
    const socket = new PhoneSocket(new Gateway(paired.token, page), quiet((status) => statuses.push(status)), (url, protocols) => {
      // Node's WebSocket takes the header a browser sets by itself.
      const next = new WebSocket(url, { protocols, headers: { Origin: origin } } as unknown as string[]);
      next.addEventListener("close", (event) => closes.push(event.code));
      return next;
    }, origin);
    cleanups.unshift(() => socket.stop());
    socket.start();
    await expect.poll(() => statuses.at(-1)).toBe("open");

    // The desktop's connection to the relay is lost, as on any change of network; this phone never used it.
    rooms.at(-1)!.close(1006, "");
    await pause(500);
    // 4403 is revocation's: the phone page forgets its pairing on it (PhoneApp.tsx).
    expect(closes).toEqual([]);
    expect(statuses.at(-1)).toBe("open");
    expect(gateway.getStatus().devices.map((device) => device.id)).toEqual([paired.device.id]);
  });

  // F3. tunnel.ts frame(): a request's body was kept until its end, whatever its size and whoever sent it.
  it("holds no more of a request than the gateway would ever take, from a phone that showed no token", async () => {
    const { tunnel, room } = await tunnelled();
    const phone = await byHand(room, 7);
    await phone.send([{ kind: "request", stream: 1, method: "POST", path: "/phone/api/v1/rpc", headers: { "content-type": "application/json" } }]);
    // 16 MiB that never ends. The gateway reads 64 KiB from a stranger and 12 MiB from a paired phone's RPC, and refuses a missing token before reading anything.
    const piece = new Uint8Array(48 * 1024);
    for (let sent = 0; sent < 16 * 1024 * 1024; sent += 8 * piece.length) {
      await phone.send(Array.from({ length: 8 }, (): Frame => ({ kind: "body", stream: 1, bytes: piece })));
    }
    // Records are handled in order: once this one is answered, all of the above has been.
    await phone.send([{ kind: "request", stream: 2, method: "GET", path: "/phone/api/v1/bootstrap", headers: {} }, { kind: "end", stream: 2 }]);
    await phone.heard((frame) => frame.stream === 2 && (frame.kind === "end" || frame.kind === "reset"));
    const phones = (tunnel as unknown as { phones: Map<number, { streams: Map<number, { body: Uint8Array[] }> }> }).phones;
    let held = 0;
    for (const entry of phones.values()) for (const stream of entry.streams.values()) for (const part of stream.body) held += part.length;
    expect(held).toBeLessThanOrEqual(12 * 1024 * 1024);
  });

  // F5. tunnel.ts openSocket(): the stream was known only once the gateway had opened it, so a close before that was lost.
  it("lets the gateway's socket go when the phone closed it while it was being opened", async () => {
    const { gateway, room, link } = await tunnelled();
    const paired = await pairDevice((await gateway.createPairingCode()).code, "Phone", link.fetch);
    const client = new Gateway(paired.token, link.fetch);
    const phone = await byHand(room, 9);
    // Four times the phone asks for its event socket and closes it at once, as the app does when it leaves the foreground while connecting.
    for (let stream = 1; stream <= 4; stream += 1) {
      const ticket = await client.socketTicket();
      await phone.send([{ kind: "socket", stream, path: "/phone/api/v1/ws", protocols: [ticket.protocol, `auth.${ticket.ticket}`] }, { kind: "close", stream, code: 1000, reason: "" }]);
      // The gateway's socket may open and is closed at once; the phone need not hear of it, hence no failure here.
      await phone.heard((frame) => frame.kind === "socketOpen" && frame.stream === stream, 1500).catch(() => undefined);
    }
    // As far as the phone knows nothing of its is open. Its next socket is its only one.
    const statuses: SocketStatus[] = [];
    const socket = new PhoneSocket(client, quiet((status) => statuses.push(status)), link.makeSocket, RELAY_LINK_ORIGIN);
    cleanups.unshift(() => socket.stop());
    socket.start();
    // Before the fix the gateway still counted the four and refused a fifth (429, "four phone sockets").
    await expect.poll(() => statuses.at(-1), { timeout: 6000 }).toBe("open");
  });

  // F6. tunnel.ts onText: a socket's message went to the relay whole, and the room closed the desktop's own connection on one over 1 MiB.
  it("carries a state larger than the relay takes in pieces, whole to the phone, and ends only the socket of a phone that cannot put them together", async () => {
    // A long list of conversations: its state is one socket message of about 1.7 MiB (the gateway allows 16 MiB).
    const sessions = Array.from({ length: 3000 }, (_, index) => ({
      sessionId: `session-${index}`, workspaceRoot: "/home/person/projects/app", workspacePath: "/home/person/projects/app", agent: "codex",
      agentVersion: "1.0.0", transport: "native", title: `Conversation ${index} about the login flow`, favorite: false, archived: false,
      createdAtUnixMs: 1, updatedAtUnixMs: 2, runtime: "ready", live: false, seq: 0, acceptsTurnSteering: false, tasks: null,
    }));
    const bridge = {
      connectionId: "service-1", observe: () => () => undefined,
      call: async (method: string) => (method === "session.list" ? { projects: [], sessions } : method === "run.list" ? { runs: [] } : {}),
    } as unknown as NonNullable<PhoneGatewayOptions["bridge"]>;
    const { gateway, room, link } = await tunnelled({ bridge, service: () => ({ connected: true, connectionId: "service-1" }) });
    const paired = await pairDevice((await gateway.createPairingCode()).code, "Phone", link.fetch);
    const statuses: SocketStatus[] = [];
    const states: PhoneState[] = [];
    const socket = new PhoneSocket(new Gateway(paired.token, link.fetch), { ...quiet((status) => statuses.push(status)), state: (state) => states.push(state) }, link.makeSocket, RELAY_LINK_ORIGIN);
    cleanups.unshift(() => socket.stop());
    socket.start();
    // The phone puts the pieces back together: the whole list arrives, and the socket stays.
    await expect.poll(() => states.at(-1)?.catalog?.sessions.length ?? 0, { timeout: 15_000 }).toBe(3000);
    expect(statuses).not.toContain("reconnecting");
    // The room closes the desktop's socket on anything larger (services/relay index.ts, 1009 "bad frame"): every phone would be dropped with it.
    const largest = Math.max(0, ...room.sent.filter((item): item is Uint8Array => typeof item !== "string").map((item) => item.length));
    expect(largest).toBeLessThanOrEqual(5 + 1024 * 1024);
    expect(room.readyState).toBe(1);
    // A phone from before pieces asks for its socket without saying it can put them together: that socket alone ends, as a WebSocket does on a message too big (1009).
    const before = await byHand(room, 77);
    const ticket = await new Gateway(paired.token, link.fetch).socketTicket();
    await before.send([{ kind: "socket", stream: 1, path: "/phone/api/v1/ws", protocols: [ticket.protocol, `auth.${ticket.ticket}`] }]);
    expect(await before.heard((frame) => frame.kind === "close" && frame.stream === 1, 15_000)).toMatchObject({ code: 1009 });
    expect(room.readyState).toBe(1);
    await expect(new Gateway(paired.token, link.fetch).bootstrap()).resolves.toMatchObject({ protocolVersion: 1 });
  });

  // F2. roomStore.ts newRelayRoom / gateway.ts revokeDevice: the room's key, in every QR code, outlived the device.
  it("leaves a revoked phone no way to the gateway through the relay", async () => {
    const { gateway, through } = await desktop();
    const link = readRelayPairingLink((await gateway.createPairingCode()).relayUrl!);
    const lost = through(link);
    const paired = await pairDevice(link.code, "Lost phone", lost.fetch);
    lost.close();
    await gateway.revokeDevice(paired.device.id);

    // What the lost phone kept: the relay's address, the room, the QR code's key, and a token that is now dead.
    const again = through(link);
    const answer = await new Gateway(paired.token, again.fetch).bootstrap().then(() => "answered", (cause: unknown) => cause);
    // The room refuses it before the desktop hears of it: no gateway answer at all.
    expect(answer).not.toBeInstanceOf(GatewayError);
    expect(String(answer)).toContain("Could not reach the relay.");
  });

  it("does not let a revoked phone keep a new phone from pairing", async () => {
    const { gateway, through } = await desktop();
    const link = readRelayPairingLink((await gateway.createPairingCode()).relayUrl!);
    const lost = through(link);
    const paired = await pairDevice(link.code, "Lost phone", lost.fetch);
    lost.close();
    await gateway.revokeDevice(paired.device.id);

    // Ten wrong codes a minute are all it takes (auth.ts); none of them reaches the desktop now.
    const again = through(link);
    for (let attempt = 0; attempt < 10; attempt += 1) await pairDevice("ZZZZ-ZZZZ-ZZZZ", "Lost phone", again.fetch).catch(() => undefined);
    const fresh = readRelayPairingLink((await gateway.createPairingCode()).relayUrl!);
    await expect(pairDevice(fresh.code, "New phone", through(fresh).fetch)).resolves.toMatchObject({ protocolVersion: 1 });
  });
});
