// @vitest-environment node
import { describe, expect, it } from "vitest";

import { GatewayError } from "../../../packages/phone-client/gateway";
import { OwnKeyUnavailable, desktopLink, ownRelayRoute } from "../../../packages/phone-client/nativePairing";
import { readRelayPairingLink, relayPairingLink } from "../../../packages/phone-client/relay/pairingLink";

const room = "r".repeat(32);
const codeKey = "c".repeat(43);
const refused = (status: number, code: string) => () => Promise.reject(new GatewayError(status, code, "refused"));

/**
 * A phone paired through the relay keeps a key of its own, or nothing: the
 * code's key ends with the code, five minutes on (the person's
 * phone showed paired and could not connect).
 */
describe("the relay key a phone keeps", () => {
  it("is its own, fetched once paired", async () => {
    await expect(ownRelayRoute({ room, key: codeKey }, async () => "o".repeat(43))).resolves.toEqual({ room, key: "o".repeat(43), own: true });
  });

  it("is never a code's key: a pairing that cannot fetch its own does not count", async () => {
    const outdated = await ownRelayRoute({ room, key: codeKey }, refused(409, "relay_outdated")).catch((error: unknown) => error);
    expect(outdated).toBeInstanceOf(OwnKeyUnavailable);
    expect(outdated).toMatchObject({ old: false });
    const old = await ownRelayRoute({ room, key: codeKey }, refused(404, "not_found")).catch((error: unknown) => error);
    expect(old).toMatchObject({ old: true });
    await expect(ownRelayRoute({ room, key: codeKey }, () => Promise.reject(new Error("socket closed")))).rejects.toMatchObject({ old: false, detail: "socket closed" });
  });

  it("is the room's one key only where the link says the key is that one", async () => {
    // A relay from before phones' own keys knows no other.
    await expect(ownRelayRoute({ room, key: codeKey, shared: true }, refused(409, "relay_outdated"))).resolves.toEqual({ room, key: codeKey });
    // Any other failure fails the pairing all the same.
    await expect(ownRelayRoute({ room, key: codeKey, shared: true }, () => Promise.reject(new Error("socket closed")))).rejects.toBeInstanceOf(OwnKeyUnavailable);
  });

  it("is told by the link: shared, or the code's own", () => {
    const relay = "https://synchord-relay.example.workers.dev";
    const shared = relayPairingLink({ relay, room, key: codeKey, code: "ABCDEFGHJKMN", shared: true });
    expect(shared.endsWith("&shared=1")).toBe(true);
    expect(readRelayPairingLink(shared)).toMatchObject({ shared: true });
    expect(desktopLink(shared).relay).toEqual({ room, key: codeKey, shared: true });
    const own = relayPairingLink({ relay, room, key: codeKey, code: "ABCDEFGHJKMN" });
    expect(readRelayPairingLink(own).shared).toBeUndefined();
    expect(desktopLink(own).relay).toEqual({ room, key: codeKey });
  });
});
