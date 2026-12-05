import { Gateway, GatewayError, pairDevice, type StoredDevice } from "./gateway";
import { desktopOrigin, pairingLink, pinnedFetch } from "./nativeAuthority";
import { RelayLink, type RelayLinkOptions } from "./relay/link";
import { base64urlBytes, isRelayPairingLink, readRelayPairingLink, relayOrigin, type RelayPairing } from "./relay/pairingLink";
import type { RelayCrypto } from "./relay/sealing";
import type { PhoneBootstrap } from "../../apps/desktop/src/phoneContract";

/**
 * How a pairing reaches its desktop through the relay: the room, and
 * the key it joins with -- this phone's own (`own`, review 1), or, for a
 * phone paired before phones had their own, the room's one key from the QR
 * code, until it fetches its own.
 */
export interface NativeRelayRoute { room: string; key: string; own?: true }

/**
 * A paired desktop as the phone keeps it. Version 1 reaches it at its
 * Tailscale address; version 2 through the person's relay, whose address is
 * then the origin -- the pairing's identity with the server and device ids,
 * as the Tailscale address is for version 1.
 */
export type NativePairing = StoredDevice & ({ version: 1; origin: string; relay?: undefined } | { version: 2; origin: string; relay: NativeRelayRoute });
export interface PairingStore {
  load(): Promise<NativePairing | undefined>;
  save(device: NativePairing): Promise<void>;
  forget(): Promise<void>;
}

export class PhoneIdentityError extends Error {
  constructor() { super("This address no longer identifies the paired desktop. Pair again to confirm it."); this.name = "PhoneIdentityError"; }
}

export class PhoneProtocolError extends Error {
  constructor() { super("This desktop uses an unsupported phone protocol. Update the phone app and desktop."); this.name = "PhoneProtocolError"; }
}

/** The initial connection and every resumed socket confirm the same pairing. */
export function verifyPairedDesktop(device: Pick<NativePairing, "serverId" | "deviceId">, bootstrap: PhoneBootstrap): void {
  if (bootstrap?.protocolVersion !== 1) throw new PhoneProtocolError();
  if (bootstrap.serverId !== device.serverId || bootstrap.device?.id !== device.deviceId) throw new PhoneIdentityError();
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const ROOM = /^[A-Za-z0-9_-]{22,64}$/;
const KEY = /^[A-Za-z0-9_-]{43}$/;

/** A scanned or pasted pairing link: a Tailscale page's, or a relay's with its room and key. */
export function desktopLink(value: string): { origin: string; code: string; relay?: LinkedRelayRoute } {
  if (!isRelayPairingLink(value)) return pairingLink(value);
  const link = readRelayPairingLink(value);
  return { origin: link.relay, code: link.code, relay: { room: link.room, key: link.key, ...(link.shared ? { shared: true as const } : {}) } };
}

/** A relay route as a pairing link gives it: `shared` where its key is the room's one key (`RelayPairing`). */
export type LinkedRelayRoute = NativeRelayRoute & { shared?: true };

/** Whether an address can be a paired desktop's: its Tailscale address, or its relay's. */
export function pairedOrigin(value: string): boolean {
  for (const read of [desktopOrigin, relayOrigin]) {
    try { if (read(value) === value) return true; } catch { /* the other kind */ }
  }
  return false;
}

/** Corrupt/old local values are never used as endpoint or bearer credentials. */
export function readPairing(value: string): NativePairing {
  const device = JSON.parse(value) as Partial<StoredDevice & { version: number; origin: string; relay: Partial<{ room: unknown; key: unknown; own: unknown }> }>;
  const relay = device?.version === 2 ? device.relay : undefined;
  if (!device || (device.version !== 1 && device.version !== 2) || typeof device.origin !== "string"
    || (device.version === 2 && (!relay || typeof relay.room !== "string" || !ROOM.test(relay.room) || typeof relay.key !== "string" || !KEY.test(relay.key)
      || (relay.own !== undefined && relay.own !== true)))
    || typeof device.token !== "string" || !/^[A-Za-z0-9_-]{43}$/.test(device.token)
    || typeof device.deviceId !== "string" || !UUID.test(device.deviceId)
    || typeof device.serverId !== "string" || !UUID.test(device.serverId)
    || typeof device.name !== "string" || !device.name.trim() || Array.from(device.name).length > 80 || /[\p{Cc}\p{Cs}]/u.test(device.name)) {
    throw new Error("The saved pairing is invalid. Pair this phone again.");
  }
  const common = { token: device.token, deviceId: device.deviceId, serverId: device.serverId, name: device.name };
  return relay ? { version: 2, origin: relayOrigin(device.origin), relay: { room: relay.room as string, key: relay.key as string, ...(relay.own === true ? { own: true as const } : {}) }, ...common }
    : { version: 1, origin: desktopOrigin(device.origin), ...common };
}

export async function pairDesktop(origin: string, code: string, name: string, request: typeof fetch): Promise<NativePairing> {
  origin = desktopOrigin(origin);
  const paired = await pairDevice(code, name, pinnedFetch(origin, request));
  if (paired.protocolVersion !== 1) throw new Error("This desktop uses an unsupported phone protocol.");
  return readPairing(JSON.stringify({ version: 1, origin, token: paired.token,
    deviceId: paired.device.id, name: paired.device.name, serverId: paired.serverId }));
}

/** A desktop or relay from before phones' own keys: the phone keeps the key it has. */
const before = (error: unknown) => error instanceof GatewayError && (error.status === 404 || error.status === 409);

/**
 * Paired, but without a key of its own to keep: the pairing does not count.
 * `old`: the desktop is from before phones' own keys. Kept, the code's key
 * would have stopped working five minutes later, with the phone shown as
 * paired (the person's phone).
 */
export class OwnKeyUnavailable extends Error {
  constructor(readonly old: boolean, readonly detail: string) {
    super(old ? "Pairing did not finish: Synchord on the desktop is too old to give this phone a key of its own. Update it, then pair again."
      : `Pairing did not finish: this phone could not get its own key (${detail}). Show a new pairing code on the desktop and try again.`);
    this.name = "OwnKeyUnavailable";
  }
}

/**
 * The key a phone keeps once paired through the relay: its own, fetched over
 * the same connection. Only a link that says its key is the room's one key
 * (`shared`, a relay from before phones' own keys) lets a phone keep that
 * one where the desktop or the relay cannot give one of its own; a code's
 * key is never kept, since it ends with the code.
 */
export async function ownRelayRoute(link: Pick<RelayPairing, "room" | "key" | "shared">, fetchKey: () => Promise<string>): Promise<NativeRelayRoute> {
  try { return { room: link.room, key: await fetchKey(), own: true }; }
  catch (error) {
    if (link.shared && before(error)) return { room: link.room, key: link.key };
    throw new OwnKeyUnavailable(error instanceof GatewayError && error.status === 404, error instanceof Error ? error.message : String(error));
  }
}

/**
 * Pairing through the relay with what its QR code gave: the room and key, and
 * the code. The QR's key lasts as long as its code, so the new
 * phone fetches its own over the same connection and keeps that.
 */
export async function pairThroughRelay(link: RelayPairing, name: string, crypto: RelayCrypto, connect?: RelayLinkOptions["connect"]): Promise<NativePairing> {
  const relay = new RelayLink({ url: link.relay, room: link.room, secret: base64urlBytes(link.key), crypto, ...(connect ? { connect } : {}) });
  try {
    const paired = await pairDevice(link.code, name, relay.fetch);
    if (paired.protocolVersion !== 1) throw new Error("This desktop uses an unsupported phone protocol.");
    const route = await ownRelayRoute(link, () => new Gateway(paired.token, relay.fetch).relayKey());
    return readPairing(JSON.stringify({ version: 2, origin: link.relay, relay: route, token: paired.token,
      deviceId: paired.device.id, name: paired.device.name, serverId: paired.serverId }));
  } finally {
    relay.close();
  }
}

/**
 * A phone paired before phones had their own keys fetches its own, with its
 * token, over the room's one key (which opens little else on a relay that
 * knows keys). The pairing to keep from now on, or none where the desktop or
 * the relay is from before.
 */
export async function upgradeRelayKey(device: NativePairing, request: typeof fetch): Promise<NativePairing | undefined> {
  if (!device.relay || device.relay.own) return undefined;
  let key: string;
  try { key = await new Gateway(device.token, request).relayKey(); }
  catch (error) { if (before(error)) return undefined; throw error; }
  return readPairing(JSON.stringify({ ...device, relay: { room: device.relay.room, key, own: true } }));
}

/**
 * Server identity is checked before opening a socket or allowing operations.
 * `request` is the network for a Tailscale pairing, pinned here to its
 * address; for a relay pairing it is the relay link's own fetch.
 */
export async function connectDesktop(device: NativePairing, request: typeof fetch, requestId: () => string) {
  const gateway = new Gateway(device.token, device.relay ? request : pinnedFetch(device.origin, request), requestId);
  const bootstrap = await gateway.bootstrap();
  verifyPairedDesktop(device, bootstrap);
  return { gateway, bootstrap };
}
