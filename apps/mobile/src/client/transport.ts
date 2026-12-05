import type { NativePairing } from "../../../../packages/phone-client/nativePairing";
import { RELAY_LINK_ORIGIN, RelayLink } from "../../../../packages/phone-client/relay/link";
import { base64urlBytes } from "../../../../packages/phone-client/relay/pairingLink";
import { nativeSocket } from "./nativeSocket";
import { expoRelayCrypto } from "./relayCrypto";

/**
 * The way to a paired desktop, as the gateway client and the event socket
 * take it: Tailscale's address, pinned, or the person's relay, whose
 * one link carries both. `request` is what the gateway client is given:
 * the network for Tailscale (connectDesktop pins it), the link's fetch for
 * the relay. `close` lets the relay go when the pairing is left.
 */
export interface DesktopWay {
  request: typeof fetch;
  makeSocket(url: string, protocols: string[]): WebSocket;
  /** The origin the event socket is opened at. */
  origin: string;
  close(): void;
}

export function desktopWay(device: NativePairing): DesktopWay {
  if (device.relay) {
    const link = new RelayLink({ url: device.origin, room: device.relay.room, secret: base64urlBytes(device.relay.key), crypto: expoRelayCrypto() });
    return { request: link.fetch, makeSocket: link.makeSocket, origin: RELAY_LINK_ORIGIN, close: () => link.close() };
  }
  return { request: (input, init) => fetch(input, init), makeSocket: nativeSocket(device.origin), origin: device.origin, close: () => undefined };
}
