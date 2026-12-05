import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterAll, describe, expect, it, vi } from "vitest";

vi.setConfig({ testTimeout: 60_000 });

import { Gateway } from "../../../../../packages/phone-client/gateway";
import { pairThroughRelay } from "../../../../../packages/phone-client/nativePairing";
import { RELAY_LINK_ORIGIN, RelayLink } from "../../../../../packages/phone-client/relay/link";
import { base64urlBytes, readRelayPairingLink } from "../../../../../packages/phone-client/relay/pairingLink";
import { webRelayCrypto } from "../../../../../packages/phone-client/relay/webCrypto";
import { PhoneSocket } from "../../../../../packages/phone-client/socket";
import { PhoneGateway } from "../phone/gateway";
import { testEncryption } from "../phone/testPush";
import { until } from "./testRelay";
import { refusalDetail, relayRefusal } from "./tunnel";

/**
 * The relay as deployed on the person's own Cloudflare account, with
 * nothing standing in: this desktop's gateway sets up a room there and runs
 * its tunnel over the internet, and a phone's own client pairs by the code's
 * relay link, reads the bootstrap and opens its event socket through it. The
 * room is given up at the end. It uses the deployed relay, so it runs only
 * when asked, with the relay's address and, once the relay has one, its
 * deployment key (`CLAIM_SECRET`), without which it sets up no room:
 *
 *   SYNCHORD_RELAY_URL=https://synchord-relay.<subdomain>.workers.dev SYNCHORD_RELAY_CLAIM=<key> \
 *     WSLENV=SYNCHORD_RELAY_URL:SYNCHORD_RELAY_CLAIM check-frontend.py --tests electron/host/relay/relay.live.test.ts
 */
const RELAY = process.env.SYNCHORD_RELAY_URL;
const CLAIM = process.env.SYNCHORD_RELAY_CLAIM;
const crypto = webRelayCrypto();
const cleanups: (() => void | Promise<void>)[] = [];
afterAll(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

async function freePort(): Promise<number> {
  return new Promise((resolve) => { const server = createServer(); server.listen(0, "127.0.0.1", () => { const { port } = server.address() as { port: number }; server.close(() => resolve(port)); }); });
}

describe.runIf(RELAY)("the deployed relay, end to end", () => {
  // A WebSocket refused before it opens says only 1006; the relay is asked why.
  it.runIf(CLAIM)("says a new room without its deployment key is refused for that key", async () => {
    const room = randomBytes(18).toString("base64url");
    const url = `${RELAY!.replace(/^http/, "ws")}/v1/rooms/${room}/host`;
    const words = await relayRefusal(url, ["synchord-relay.v1", `auth.${"a".repeat(43)}`]);
    expect(refusalDetail(words)).toBe("relay_claim_required");
  });

  it("pairs a phone through it and carries its bootstrap and event socket, sealed", async () => {
    const root = mkdtempSync(join(tmpdir(), "synchord-relay-live-"));
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    const gateway = new PhoneGateway({ directory: join(root, "phone"), staticRoot: join(root, "static"), service: () => ({ connected: false, connectionId: null }), encryption: testEncryption() });
    cleanups.push(() => gateway.stop());
    await gateway.configure({ enabled: true, port: await freePort() });
    const started = Date.now();
    await gateway.setUpRelay({ url: RELAY!, ...(CLAIM ? { claim: CLAIM } : {}) });
    // The room is given up on the person's relay however the test ends.
    cleanups.push(async () => { await gateway.removeRelay().catch(() => undefined); });
    await until(() => (gateway.getStatus().relay.state === "connected" ? true : undefined), 30_000);
    const tunnelUp = Date.now() - started;
    const pairing = await gateway.createPairingCode();
    const link = readRelayPairingLink(pairing.relayUrl!);
    const pairedAt = Date.now();
    // With the code's key, which opens pairing alone; the phone keeps a key of its own.
    const paired = await pairThroughRelay(link, "Relay live phone", crypto);
    const pairTime = Date.now() - pairedAt;
    expect(paired.relay).toMatchObject({ room: link.room, own: true });
    const phone = new RelayLink({ url: link.relay, room: link.room, secret: base64urlBytes(paired.relay!.key), crypto });
    cleanups.push(() => phone.close());
    const client = new Gateway(paired.token, phone.fetch);
    expect((await client.bootstrap()).serverId).toBe(paired.serverId);
    const states: unknown[] = [];
    const socket = new PhoneSocket(client, { status: () => undefined, state: (state) => states.push(state), event: () => undefined, request: () => undefined, dismiss: () => undefined },
      phone.makeSocket, RELAY_LINK_ORIGIN);
    cleanups.push(() => socket.stop());
    socket.start();
    await until(() => states[0], 30_000);
    const watchedAt = Date.now();
    await expect(socket.watch([])).resolves.toMatchObject({ sessionIds: [] });
    console.log(`relay live: tunnel up in ${tunnelUp} ms, pairing in ${pairTime} ms, a watch answered in ${Date.now() - watchedAt} ms`);
    socket.stop();
    phone.close();
    // Give the room up, as Remove relay does.
    expect((await gateway.removeRelay()).relay).toMatchObject({ url: null, state: "stopped" });
  });
});
