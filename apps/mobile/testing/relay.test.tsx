// @vitest-environment node
import { randomBytes, webcrypto } from "node:crypto";
import { describe, expect, it, vi } from "vitest";
vi.mock("expo", () => ({ NativeModule: class {}, registerWebModule: (Module: new () => unknown) => new Module() }));
vi.mock("expo-modules-core", () => ({ CodedError: class extends Error {} }));
vi.mock("expo-crypto", async () => {
  // The installed SDK's own AES-GCM (its web build, on WebCrypto) and a real
  // SHA-256: what differs on a phone is Android's native implementation,
  // which only a phone accepts.
  const { default: aes } = await import("../node_modules/expo-crypto/src/aes/ExpoCryptoAES.web");
  return { AESEncryptionKey: aes.EncryptionKey, AESSealedData: aes.SealedData,
    aesEncryptAsync: aes.encryptAsync.bind(aes), aesDecryptAsync: aes.decryptAsync.bind(aes),
    CryptoDigestAlgorithm: { SHA256: "SHA-256" },
    digest: (algorithm: string, data: Uint8Array) => webcrypto.subtle.digest(algorithm, data),
    getRandomBytes: (length: number) => new Uint8Array(randomBytes(length)) };
});
import { desktopLink, pairedOrigin, readPairing } from "../src/client/pairing";
import { expoRelayCrypto } from "../src/client/relayCrypto";
import { desktopWelcome, phoneAccepts, phoneHello, roomKeys } from "../../../packages/phone-client/relay/sealing";
import { webRelayCrypto } from "../../../packages/phone-client/relay/webCrypto";

const RELAY = "https://synchord-relay.example.workers.dev";
const room = "Rm4kQ2pX9vLs7TzW1yBn8cHdqZ0aJ3eF", key = "k".repeat(43);
const text = new TextEncoder(), read = new TextDecoder();

describe("the relay on Android", () => {
  it("agrees keys with the desktop and opens what it seals, both ways, with Expo's cryptography", async () => {
    const phone = expoRelayCrypto(), desktop = webRelayCrypto();
    const secret = new Uint8Array(randomBytes(32));
    const mine = await roomKeys(phone, secret), theirs = await roomKeys(desktop, secret);
    expect(mine.joinToken).toBe(theirs.joinToken);
    expect([...mine.tunnelKey]).toEqual([...theirs.tunnelKey]);
    const { hello, nonce } = phoneHello(phone);
    const { welcome, channel: atDesktop } = await desktopWelcome(desktop, theirs.tunnelKey, hello);
    const atPhone = await phoneAccepts(phone, mine.tunnelKey, nonce, welcome);
    expect(read.decode(await atDesktop.open(await atPhone.seal(text.encode("一句话 from the phone"))))).toBe("一句话 from the phone");
    expect(read.decode(await atPhone.open(await atDesktop.seal(text.encode("the desktop's answer"))))).toBe("the desktop's answer");
    // A welcome under another key is refused.
    const stranger = await roomKeys(desktop, new Uint8Array(randomBytes(32)));
    const second = phoneHello(phone);
    const forged = await desktopWelcome(desktop, stranger.tunnelKey, second.hello);
    await expect(phoneAccepts(phone, mine.tunnelKey, second.nonce, forged.welcome)).rejects.toThrow("did not prove");
  });

  it("reads a relay's QR link and keeps a relay pairing whole", () => {
    expect(desktopLink(`${RELAY}/pair#room=${room}&key=${key}&pair=abcd-efgh-jkmn`)).toEqual({ origin: RELAY, code: "ABCDEFGHJKMN", relay: { room, key } });
    expect(desktopLink("https://pc.tailnet.ts.net/phone/#pair=ABCDEFGHJKMN")).toEqual({ origin: "https://pc.tailnet.ts.net", code: "ABCDEFGHJKMN" });
    expect(() => desktopLink(`${RELAY}/pair#room=short&key=${key}&pair=ABCDEFGHJKMN`)).toThrow();
    const saved = { version: 2, origin: RELAY, relay: { room, key }, token: "A".repeat(43), deviceId: "22222222-2222-4222-8222-222222222222",
      serverId: "11111111-1111-4111-8111-111111111111", name: "Android phone" };
    expect(readPairing(JSON.stringify(saved))).toEqual(saved);
    // A key of its own is kept as such; anything else in its place is not a pairing.
    const own = { ...saved, relay: { room, key, own: true } };
    expect(readPairing(JSON.stringify(own))).toEqual(own);
    expect(() => readPairing(JSON.stringify({ ...saved, relay: { room, key, own: "yes" } }))).toThrow();
    expect(() => readPairing(JSON.stringify({ ...saved, relay: { room, key: "short" } }))).toThrow();
    // A relay's address is no Tailscale address, and a relay pairing has its room.
    expect(() => readPairing(JSON.stringify({ ...saved, version: 1 }))).toThrow();
    expect(() => readPairing(JSON.stringify({ ...saved, relay: undefined }))).toThrow();
    expect([pairedOrigin(RELAY), pairedOrigin("https://pc.tailnet.ts.net"), pairedOrigin("http://pc.tailnet.ts.net"), pairedOrigin(`${RELAY}/pair`)]).toEqual([true, true, false, false]);
  });
});
