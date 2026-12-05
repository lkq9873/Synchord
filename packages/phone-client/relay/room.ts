/**
 * The relay's room as both ends dial it (services/relay): the protocol
 * each offers, the room's address for each side, and the socket each holds.
 */

/** The subprotocol both sides speak; the others they offer carry their proof. */
export const RELAY_PROTOCOL = "synchord-relay.v1";

/** A desktop's message to or from one phone: this byte, the phone's connection number (u32), the payload. */
export const RELAY_DATA = 1;

/** A relay connection as either end holds it: a WebSocket, or a stand-in in tests. */
export interface RelaySocketLike {
  binaryType: string;
  readyState: number;
  send(data: string | Uint8Array): void;
  close(code?: number, reason?: string): void;
  onopen: (() => void) | null;
  onmessage: ((event: { data: string | ArrayBuffer }) => void) | null;
  onclose: ((event: { code: number; reason: string }) => void) | null;
  onerror: (() => void) | null;
}

/** The room's address for the desktop (`host`) or a phone, from the relay's `https://` address. */
export function roomAddress(url: string, room: string, side: "host" | "phone"): string {
  return `${url.replace(/^http/, "ws").replace(/\/$/, "")}/v1/rooms/${room}/${side}`;
}

export function defaultRelaySocket(url: string, protocols: string[]): RelaySocketLike {
  return new WebSocket(url, protocols) as unknown as RelaySocketLike;
}
