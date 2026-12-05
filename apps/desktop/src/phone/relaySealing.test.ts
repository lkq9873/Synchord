import { describe, expect, it, vi } from "vitest";

import { Batcher, CHUNK, MAX_RECORD, bodyFrames, decodeFrames, encodeFrames, type Frame } from "../../../../packages/phone-client/relay/frames";
import { RelaySealError, base64url, desktopWelcome, hkdf, hmac, phoneAccepts, phoneHello, roomKeys } from "../../../../packages/phone-client/relay/sealing";
import { webRelayCrypto } from "../../../../packages/phone-client/relay/webCrypto";

const crypto = webRelayCrypto();
const hex = (text: string) => Uint8Array.from(text.match(/../g)!.map((byte) => parseInt(byte, 16)));
const toHex = (bytes: Uint8Array) => [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
const bytes = (text: string) => new TextEncoder().encode(text);

describe("the primitives, against their RFCs' own vectors", () => {
  it("computes HMAC-SHA-256 (RFC 4231, cases 1, 2 and 6)", async () => {
    expect(toHex(await hmac(crypto, hex("0b".repeat(20)), bytes("Hi There")))).toBe("b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
    expect(toHex(await hmac(crypto, bytes("Jefe"), bytes("what do ya want for nothing?")))).toBe("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    expect(toHex(await hmac(crypto, hex("aa".repeat(131)), bytes("Test Using Larger Than Block-Size Key - Hash Key First")))).toBe("60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
  });
  it("computes HKDF-SHA-256 (RFC 5869, case 1)", async () => {
    const okm = await hkdf(crypto, hex("0b".repeat(22)), hex("000102030405060708090a0b0c"), hex("f0f1f2f3f4f5f6f7f8f9"), 42);
    expect(toHex(okm)).toBe("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865");
  });
});

describe("a room and its sealed channel", () => {
  const secret = Uint8Array.from({ length: 32 }, (_, index) => index);

  it("gives the relay a token and its hash, and the two ends a key the relay never sees", async () => {
    const keys = await roomKeys(crypto, secret);
    expect(keys.joinToken).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(keys.joinHash).toBe(base64url(await crypto.sha256(bytes(keys.joinToken))));
    expect(base64url(keys.tunnelKey)).not.toBe(keys.joinToken);
    expect(await roomKeys(crypto, secret)).toEqual(keys);
    await expect(roomKeys(crypto, secret.slice(0, 16))).rejects.toThrow(RelaySealError);
  });

  async function connected() {
    const { tunnelKey } = await roomKeys(crypto, secret);
    const { hello, nonce } = phoneHello(crypto);
    const { welcome, channel: desktop } = await desktopWelcome(crypto, tunnelKey, hello);
    const phone = await phoneAccepts(crypto, tunnelKey, nonce, welcome);
    return { tunnelKey, hello, nonce, welcome, desktop, phone };
  }

  it("agrees a channel both ways, each record opening once and in its turn", async () => {
    const { desktop, phone } = await connected();
    const first = await phone.seal(bytes("one")), second = await phone.seal(bytes("two"));
    // Out of turn, repeated or changed, a record ends the channel's trust.
    await expect(desktop.open(second)).rejects.toThrow(/out of order/);
    expect(new TextDecoder().decode(await desktop.open(first))).toBe("one");
    await expect(desktop.open(first)).rejects.toThrow(/out of order/);
    const changed = second.slice(); changed[changed.length - 1] ^= 1;
    await expect(desktop.open(changed)).rejects.toThrow(/did not open/);
    expect(new TextDecoder().decode(await desktop.open(second))).toBe("two");
    expect(new TextDecoder().decode(await phone.open(await desktop.seal(bytes("back"))))).toBe("back");
    // What one direction sealed does not open as the other's.
    await expect(phone.open(await phone.seal(bytes("mine")))).rejects.toThrow(RelaySealError);
  });

  it("keeps each connection's records to it", async () => {
    const a = await connected(), b = await connected();
    await expect(b.desktop.open(await a.phone.seal(bytes("for a")))).rejects.toThrow(/did not open/);
  });

  it("refuses a desktop that does not hold the key, and a stranger's hello", async () => {
    const { nonce, welcome } = await connected();
    const other = (await roomKeys(crypto, Uint8Array.from({ length: 32 }, () => 7))).tunnelKey;
    await expect(phoneAccepts(crypto, other, nonce, welcome)).rejects.toThrow(/did not prove/);
    await expect(desktopWelcome(crypto, other, new Uint8Array([1, 9, ...new Uint8Array(16)]))).rejects.toThrow(/protocol 9/);
    await expect(desktopWelcome(crypto, other, new Uint8Array([3, 1]))).rejects.toThrow(/Not a hello/);
  });
});

describe("frames in records", () => {
  it("carries every kind of frame whole", () => {
    const frames: Frame[] = [
      { kind: "request", stream: 1, method: "POST", path: "/phone/api/v1/rpc", headers: { authorization: "Bearer x", "content-type": "application/json" } },
      { kind: "body", stream: 1, bytes: bytes('{"a":1}') },
      { kind: "end", stream: 1 },
      { kind: "response", stream: 1, status: 201, headers: { "content-type": "application/json" } },
      { kind: "socket", stream: 2, path: "/phone/api/v1/ws", protocols: ["synchord-phone.v1", "auth.t"] },
      { kind: "socketOpen", stream: 2, protocol: "synchord-phone.v1" },
      { kind: "text", stream: 2, text: "{\"type\":\"state\",\"中文\":true}" },
      { kind: "close", stream: 2, code: 1000, reason: "done" },
      { kind: "reset", stream: 3, message: "The gateway did not answer." },
    ];
    expect(decodeFrames(encodeFrames(frames))).toEqual(frames);
    expect(() => decodeFrames(encodeFrames(frames).slice(0, 20))).toThrow();
  });

  it("cuts a body into pieces and ends it", () => {
    const body = new Uint8Array(CHUNK * 4 + 10).map((_, index) => index % 251);
    const frames = bodyFrames(5, body);
    expect(frames.map((frame) => frame.kind)).toEqual(["body", "body", "body", "body", "body", "end"]);
    const joined = new Uint8Array(frames.flatMap((frame) => frame.kind === "body" ? [...frame.bytes] : []));
    expect(joined).toEqual(body);
  });

  it("sends a busy stream's frames as few records, none past the bound", () => {
    vi.useFakeTimers();
    try {
      const records: Uint8Array[] = [];
      const batch = new Batcher((record) => records.push(record));
      for (let index = 0; index < 200; index += 1) batch.push({ kind: "text", stream: 2, text: `{"seq":${index},"event":"agent_message_chunk"}` });
      expect(records).toHaveLength(0);
      vi.advanceTimersByTime(50);
      expect(records).toHaveLength(1);
      expect(decodeFrames(records[0])).toHaveLength(200);
      // A large body goes in records of at most MAX_RECORD, in order.
      for (const frame of bodyFrames(7, new Uint8Array(300 * 1024))) batch.push(frame);
      batch.flush();
      expect(records.length).toBeGreaterThan(5);
      expect(records.every((record) => record.length <= MAX_RECORD + CHUNK)).toBe(true);
      const frames = records.slice(1).flatMap((record) => decodeFrames(record));
      expect(frames.at(-1)).toEqual({ kind: "end", stream: 7 });
      expect(frames.reduce((sum, frame) => sum + (frame.kind === "body" ? frame.bytes.length : 0), 0)).toBe(300 * 1024);
    } finally { vi.useRealTimers(); }
  });
});
