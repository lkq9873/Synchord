import { normalizePairingCode } from "../gateway";

/**
 * The relay's side of pairing: the relay's address as both ends keep
 * it, and the link the desktop's QR code carries for a phone to pair through
 * it. The room and its key ride in the link's fragment, which a browser never
 * sends to any server, beside the one-time pairing code.
 */

const ROOM = /^[A-Za-z0-9_-]{22,64}$/;
const KEY = /^[A-Za-z0-9_-]{43}$/;

/** A relay's address: an https origin with nothing after it. */
export function relayOrigin(value: string): string {
  let url: URL;
  try { url = new URL(value.trim()); } catch { throw new Error("Enter the relay's https address."); }
  const labels = url.hostname.split(".");
  if (url.protocol !== "https:" || url.username || url.password || url.search || url.hash || url.port
    || !["", "/"].includes(url.pathname) || labels.length < 2
    || labels.some((label) => !/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label))) {
    throw new Error("Use the relay's https address, without a path, port or login details.");
  }
  return url.origin;
}

export interface RelayPairing {
  relay: string;
  room: string;
  /** The pairing secret, base64url. */
  key: string;
  code: string;
  /**
   * The key is the room's one key, which outlasts the code: a relay from
   * before phones' own keys knows no other. Absent, the key is the code's
   * own and ends with it, and a phone must not keep it.
   */
  shared?: true;
}

export function relayPairingLink({ relay, room, key, code, shared }: RelayPairing): string {
  return `${relayOrigin(relay)}/pair#room=${room}&key=${key}&pair=${code}${shared ? "&shared=1" : ""}`;
}

/** A scanned or pasted relay link, checked whole before anything is dialed. */
export function readRelayPairingLink(value: string): RelayPairing {
  let url: URL;
  try { url = new URL(value.trim()); } catch { throw new Error("Scan the pairing code from Synchord's phone settings."); }
  const relay = relayOrigin(`${url.protocol}//${url.host}`);
  if (url.pathname !== "/pair" || url.search || url.username || url.password) throw new Error("Use a pairing code from Synchord's phone settings.");
  const fields = Object.fromEntries(url.hash.slice(1).split("&").map((pair) => { const at = pair.indexOf("="); return at < 0 ? [pair, ""] : [pair.slice(0, at), pair.slice(at + 1)]; }));
  const code = normalizePairingCode(fields.pair ?? "");
  if (!ROOM.test(fields.room ?? "") || !KEY.test(fields.key ?? "") || !/^[0-9A-HJKMNP-TV-Z]{12}$/.test(code)) {
    throw new Error("The relay pairing code is incomplete. Show a new one on the desktop.");
  }
  return { relay, room: fields.room, key: fields.key, code, ...(fields.shared === "1" ? { shared: true as const } : {}) };
}

/** Whether a scanned or pasted link is a relay's, not a Tailscale address. */
export function isRelayPairingLink(value: string): boolean {
  try { return new URL(value.trim()).pathname === "/pair"; } catch { return false; }
}

export function base64urlBytes(text: string): Uint8Array {
  const binary = atob(text.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (text.length % 4)) % 4));
  return Uint8Array.from(binary, (character) => character.charCodeAt(0));
}
