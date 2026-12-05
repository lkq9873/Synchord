import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it, vi } from "vitest";

vi.setConfig({ testTimeout: 20_000 });

import { Gateway } from "../../../../../packages/phone-client/gateway";
import { connectDesktop, pairThroughRelay, upgradeRelayKey, type NativePairing } from "../../../../../packages/phone-client/nativePairing";
import { RelayLink } from "../../../../../packages/phone-client/relay/link";
import { base64urlBytes, readRelayPairingLink, relayOrigin } from "../../../../../packages/phone-client/relay/pairingLink";
import { roomKeys } from "../../../../../packages/phone-client/relay/sealing";
import { webRelayCrypto } from "../../../../../packages/phone-client/relay/webCrypto";
import type { PhoneLocalStatus } from "../../../src/phoneContract";
import { phoneCommand } from "../phone/commands";
import { PhoneGateway, type PhoneGatewayOptions } from "../phone/gateway";
import { EncryptedNativePushStore } from "../phone/nativePushStore";
import type { PushEncryption } from "../phone/pushStore";
import { fixtureFcmCredentials, fixtureFcmRegistration } from "../phone/testFcm";
import { testEncryption } from "../phone/testPush";
import { StandInRelay, until } from "./testRelay";

const crypto = webRelayCrypto();
const RELAY = "https://synchord-relay.example.workers.dev";
const cleanups: (() => void | Promise<void>)[] = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0)) await cleanup(); });

async function freePort(): Promise<number> {
  return new Promise((resolve) => { const server = createServer(); server.listen(0, "127.0.0.1", () => { const { port } = server.address() as { port: number }; server.close(() => resolve(port)); }); });
}

/** A desktop with phone access on and no Tailscale address; the relay sockets it opens are kept for the test, and open a moment later. */
async function desktop(root = mkdtempSync(join(tmpdir(), "synchord-relay-host-")), encryption: PushEncryption = testEncryption(), options: Partial<PhoneGatewayOptions> = {}) {
  const rooms: StandInRelay[] = [];
  /** Whether the relay the desktop dials next is one from before keys, or holds its answers to the keys. */
  const relay = { old: false, hold: false };
  const gateway = new PhoneGateway({
    directory: join(root, "phone"), staticRoot: join(root, "static"), service: () => ({ connected: false, connectionId: null }), encryption,
    relayConnect: (url, protocols) => { const room = new StandInRelay(url, protocols, relay.old, relay.hold); rooms.push(room); setTimeout(() => room.open(), 0); return room; },
    ...options,
  });
  cleanups.push(() => gateway.stop());
  await gateway.configure({ enabled: true, port: await freePort() });
  return { gateway, rooms, root, encryption, relay };
}

/** Connected to its relay; a relay that knows keys has taken them. */
const connected = async (gateway: PhoneGateway, keyed = true) => {
  await until(() => (gateway.getStatus().relay.state === "connected" ? true : undefined));
  if (keyed) await until(() => ((gateway as unknown as { tunnel?: { tunnel: { keyed: boolean } } }).tunnel?.tunnel.keyed ? true : undefined));
};
/** A phone's link to the room with the key it holds. */
const linkTo = (room: StandInRelay, pairing: Pick<NativePairing, "origin"> & { relay?: { room: string; key: string } }) => {
  const link = new RelayLink({ url: pairing.origin, room: pairing.relay!.room, secret: base64urlBytes(pairing.relay!.key), crypto, connect: (url, protocols) => room.join(url, protocols) });
  cleanups.unshift(() => link.close());
  return link;
};

describe("the desktop's relay, set up in phone settings", () => {
  it("makes a room on the person's relay and pairs a phone through it, with no Tailscale address", async () => {
    const { gateway, rooms, root } = await desktop();
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    await expect(gateway.createPairingCode()).rejects.toMatchObject({ code: "service_unavailable" });
    const status = await phoneCommand(gateway, "phoneSetUpRelay", { url: `${RELAY}/` }) as PhoneLocalStatus;
    expect(status.relay).toMatchObject({ available: true, url: RELAY });
    const room = await until(() => rooms[0]);
    await connected(gateway);
    // The QR code's link carries the room and this code's own key, which the relay takes for the code's time; the desktop's own
    // secret stays on the desktop.
    const pairing = await gateway.createPairingCode();
    expect(pairing.url).toBe(pairing.relayUrl);
    const link = readRelayPairingLink(pairing.relayUrl!);
    expect(room.url).toBe(`wss://synchord-relay.example.workers.dev/v1/rooms/${link.room}/host`);
    const hostSecret = room.protocols.find((item) => item.startsWith("auth."))!.slice(5);
    expect(pairing.relayUrl).not.toContain(hostSecret);
    const { joinHash } = await roomKeys(crypto, base64urlBytes(link.key));
    expect(room.named()).toContainEqual({ h: joinHash, n: 2 });
    expect(room.protocols).not.toContain(`join.${joinHash}`);
    // What is kept on disk is sealed.
    const saved = readFileSync(join(root, "phone", "relay-room.json"), "utf8");
    for (const secret of [link.key, hostSecret, link.room]) expect(saved).not.toContain(secret);
    // A phone pairs with what the link gave it, through the relay alone, and keeps a key of its own.
    const paired = await pairThroughRelay(link, "Relay phone", crypto, (url, protocols) => room.join(url, protocols));
    expect(paired.relay).toMatchObject({ room: link.room, own: true });
    expect(paired.relay!.key).not.toBe(link.key);
    const { gateway: client, bootstrap } = await connectDesktop(paired, linkTo(room, paired).fetch, () => "request-1");
    expect(bootstrap.serverId).toBe(paired.serverId);
    expect(await client.socketTicket()).toMatchObject({ protocol: expect.any(String) });
  });

  it("lets Android notifications through for a desktop reached by its relay alone, kept under the relay's address", async () => {
    const { gateway, rooms, root, encryption } = await desktop(undefined, undefined, { fcm: fixtureFcmCredentials, fcmSender: async () => ({ outcome: "accepted" }) });
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    // A sender with no way for phones to reach this desktop sends nothing, and says why.
    expect(gateway.getStatus().nativePush).toMatchObject({ configured: true, available: false, reason: "Turn on phone access and connect the relay first." });
    await gateway.setUpRelay({ url: RELAY });
    expect(gateway.getStatus().nativePush).toMatchObject({ configured: true, available: true });
    const room = await until(() => rooms[0]);
    await connected(gateway);
    const link = readRelayPairingLink((await gateway.createPairingCode()).relayUrl!);
    const paired = await pairThroughRelay(link, "Relay phone", crypto, (url, protocols) => room.join(url, protocols));
    const client = new Gateway(paired.token, linkTo(room, paired).fetch);
    expect((await client.bootstrap()).features).toContain("native_push");
    expect(await client.registerNativePush(fixtureFcmRegistration())).toMatchObject({ subscribed: true });
    expect(new EncryptedNativePushStore(join(root, "phone"), encryption).state!.registrations.map((entry) => entry.origin)).toEqual([RELAY]);
    // Leaving the relay leaves phones no way in, and nothing is sent.
    await gateway.removeRelay();
    expect(gateway.getStatus().nativePush).toMatchObject({ available: false });
  });

  it("keeps its room across a restart, and the same address again keeps it", async () => {
    const first = await desktop();
    cleanups.push(() => rmSync(first.root, { recursive: true, force: true }));
    await first.gateway.setUpRelay({ url: RELAY });
    const before = await until(() => first.rooms[0]);
    await first.gateway.stop();
    const second = await desktop(first.root, first.encryption);
    const after = await until(() => second.rooms[0]);
    expect(after.url).toBe(before.url);
    expect(after.protocols).toEqual(before.protocols);
    await connected(second.gateway);
    await second.gateway.setUpRelay({ url: RELAY });
    expect(second.rooms).toHaveLength(1);
  });

  it("follows phone access off and on, and leaving the relay gives the room up", async () => {
    const { gateway, rooms, root } = await desktop();
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    await gateway.setUpRelay({ url: RELAY });
    await connected(gateway);
    expect((await gateway.configure({ enabled: false })).relay).toMatchObject({ url: RELAY, state: "stopped" });
    expect(rooms[0].readyState).toBe(3);
    await gateway.configure({ enabled: true });
    const again = await until(() => rooms[1]);
    expect(again.url).toBe(rooms[0].url);
    await connected(gateway);
    const status = await phoneCommand(gateway, "phoneRemoveRelay", {}) as PhoneLocalStatus;
    expect(again.sent).toContain(JSON.stringify({ t: "forget" }));
    expect(status.relay).toMatchObject({ url: null, state: "stopped" });
    expect(existsSync(join(root, "phone", "relay-room.json"))).toBe(false);
    await expect(gateway.createPairingCode()).rejects.toMatchObject({ code: "service_unavailable" });
  });

  // The QR code's key opened everything for every phone, for as
  // long as the relay's address stayed the same.
  it("gives each phone a key of its own; the QR code's opens only pairing; revoking a phone withdraws its key", async () => {
    const { gateway, rooms, root } = await desktop();
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    await gateway.setUpRelay({ url: RELAY });
    const room = await until(() => rooms[0]);
    await connected(gateway);
    const link = readRelayPairingLink((await gateway.createPairingCode()).relayUrl!);
    const paired = await pairThroughRelay(link, "Relay phone", crypto, (url, protocols) => room.join(url, protocols));
    const own = (await roomKeys(crypto, base64urlBytes(paired.relay!.key))).joinHash;
    expect(room.named()).toContainEqual({ h: own, n: 4 });
    // With the QR code's key the token reaches nothing but pairing.
    const qr = linkTo(room, { origin: link.relay, relay: link });
    // Only an app from before phones' own keys does that: it is told to update and pair again, and the desktop says so too.
    await expect(new Gateway(paired.token, qr.fetch).bootstrap()).rejects.toThrow("Synchord on this phone is too old: update the app, then pair it again.");
    expect(gateway.getStatus().relay.refused).toMatchObject({ reason: "old_app" });
    // A new pairing code: the note has done its work.
    await gateway.createPairingCode();
    expect(gateway.getStatus().relay.refused).toBeUndefined();
    // With its own, everything; the same key is given again when asked again.
    const mine = linkTo(room, paired);
    expect((await new Gateway(paired.token, mine.fetch).bootstrap()).device.id).toBe(paired.deviceId);
    await expect(new Gateway(paired.token, mine.fetch).relayKey()).resolves.toBe(paired.relay!.key);
    // Revoked: its key and the code's are withdrawn, what it had open is let go, and it gets in no more.
    const phoneSocket = room.phones.size;
    expect(phoneSocket).toBeGreaterThan(0);
    await gateway.revokeDevice(paired.deviceId);
    expect(room.named()!.map((key) => key.h)).not.toContain(own);
    expect(room.named()!.map((key) => key.h)).not.toContain((await roomKeys(crypto, base64urlBytes(link.key))).joinHash);
    await until(() => ([...room.phones.values()].every((phone) => phone.key !== own) ? true : undefined));
    const after = linkTo(room, paired);
    await expect(new Gateway(paired.token, after.fetch).bootstrap()).rejects.toThrow("Could not reach the relay.");
  });

  // The deployed relay, 2026-11-15: a code made as the tunnel connected,
  // before the relay had answered the keys, carried the room's one key, with
  // which no relay that knows keys lets a phone pair.
  it("gives a code made before the relay has answered the keys a key of its own", async () => {
    const { gateway, rooms, root, relay } = await desktop();
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    relay.hold = true;
    await gateway.setUpRelay({ url: RELAY });
    const room = await until(() => rooms[0]);
    await connected(gateway, false);
    const made = gateway.createPairingCode();
    await new Promise((resolve) => setTimeout(resolve, 20));
    room.holdKeys = false;
    room.answerKeys();
    const link = readRelayPairingLink((await made).relayUrl!);
    expect(room.protocols).not.toContain(`join.${(await roomKeys(crypto, base64urlBytes(link.key))).joinHash}`);
    const paired = await pairThroughRelay(link, "Relay phone", crypto, (url, protocols) => room.join(url, protocols));
    expect(paired.relay).toMatchObject({ room: link.room, own: true });
  });

  it("gives a code made while the relay is away a key of its own, told to the relay when it is back", async () => {
    const { gateway, rooms, root } = await desktop();
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    await gateway.setUpRelay({ url: RELAY });
    const first = await until(() => rooms[0]);
    await connected(gateway);
    first.close(1006, "gone");
    await until(() => (gateway.getStatus().relay.state === "offline" ? true : undefined));
    const link = readRelayPairingLink((await gateway.createPairingCode()).relayUrl!);
    expect(first.protocols).not.toContain(`join.${(await roomKeys(crypto, base64urlBytes(link.key))).joinHash}`);
    const second = await until(() => rooms[1], 8000);
    await connected(gateway);
    const paired = await pairThroughRelay(link, "Relay phone", crypto, (url, protocols) => second.join(url, protocols));
    expect(paired.relay).toMatchObject({ room: link.room, own: true });
  });

  it("lets a phone paired through a relay from before keys fetch its own once the relay knows them", async () => {
    // A relay from before leaves the keys unanswered: told so a moment later here.
    const { gateway, rooms, root, relay } = await desktop(undefined, undefined, { relayKeysMs: 300 });
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    relay.old = true;
    await gateway.setUpRelay({ url: RELAY });
    const first = await until(() => rooms[0]);
    await connected(gateway, false);
    // A relay from before: the QR code carries the room's one key, and no phone gets one of its own.
    const link = readRelayPairingLink((await gateway.createPairingCode()).relayUrl!);
    expect(first.protocols).toContain(`join.${(await roomKeys(crypto, base64urlBytes(link.key))).joinHash}`);
    const paired = await pairThroughRelay(link, "Relay phone", crypto, (url, protocols) => first.join(url, protocols));
    expect(link.shared).toBe(true);
    expect(paired.relay).toEqual({ room: link.room, key: link.key });
    await expect(new Gateway(paired.token, linkTo(first, paired).fetch).relayKey()).rejects.toMatchObject({ status: 409, code: "relay_outdated" });
    // The relay deployed again: the room's one key opens the phone's bootstrap and its own key, nothing more.
    relay.old = false;
    first.close(1006, "deployed");
    const second = await until(() => rooms[1], 8000);
    await connected(gateway);
    const before = linkTo(second, paired);
    const { gateway: client } = await connectDesktop(paired, before.fetch, () => "request-1");
    await expect(client.socketTicket()).rejects.toThrow("Update Synchord on this phone");
    const keyed = await upgradeRelayKey(paired, before.fetch);
    expect(keyed?.relay).toMatchObject({ room: link.room, own: true });
    expect(await new Gateway(keyed!.token, linkTo(second, keyed!).fetch).socketTicket()).toMatchObject({ protocol: expect.any(String) });
    // Asked again, a phone that has its own key does not ask.
    await expect(upgradeRelayKey(keyed!, before.fetch)).resolves.toBeUndefined();
  });

  // Anyone who learned the relay's address could claim a room on it.
  it("claims a new room with the relay's deployment key when it is given one", async () => {
    const { gateway, rooms, root } = await desktop();
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    await expect(phoneCommand(gateway, "phoneSetUpRelay", { url: RELAY, claim: "short" })).rejects.toMatchObject({ status: 400, code: "relay_claim_invalid" });
    const claim = "c".repeat(43);
    await phoneCommand(gateway, "phoneSetUpRelay", { url: RELAY, claim: ` ${claim} ` });
    const room = await until(() => rooms[0]);
    expect(room.protocols).toContain(`claim.${claim}`);
    expect(readFileSync(join(root, "phone", "relay-room.json"), "utf8")).not.toContain(claim);
  });

  it("takes only a relay's https address, and a phone takes only a whole relay link", async () => {
    const { gateway, root } = await desktop();
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    for (const url of ["http://synchord-relay.example.workers.dev", `${RELAY}/v1`, `${RELAY}?x=1`, "https://user:pass@relay.example.dev", "https://localhost", "https://relay.example.dev:8443"]) {
      await expect(phoneCommand(gateway, "phoneSetUpRelay", { url })).rejects.toMatchObject({ status: 400, code: "relay_url_invalid" });
    }
    expect(relayOrigin("  https://Relay.Example.dev/ ")).toBe("https://relay.example.dev");
    expect(() => readRelayPairingLink(`${RELAY}/pair#room=short&key=${"k".repeat(43)}&pair=ABCDEFGHJKMN`)).toThrow("incomplete");
    expect(() => readRelayPairingLink(`${RELAY}/phone/#pair=ABCDEFGHJKMN`)).toThrow();
    expect(readRelayPairingLink(`${RELAY}/pair#room=${"r".repeat(32)}&key=${"k".repeat(43)}&pair=abcd-efgh-jkmn`)).toEqual({ relay: RELAY, room: "r".repeat(32), key: "k".repeat(43), code: "ABCDEFGHJKMN" });
  });
});
