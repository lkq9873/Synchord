import { Duplex } from "node:stream";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PhoneWebSocket } from "./websocket";

import { masked } from "./testFrames";
function fixture() {
  const sent: Buffer[] = [], messages: string[] = [];
  const socket = new Duplex({ read() {}, write(chunk, _, done) { sent.push(Buffer.from(chunk)); done(); } });
  const ended = vi.fn();
  const peer = new PhoneWebSocket(socket, (text) => messages.push(text), ended);
  return { sent, messages, socket, peer, ended };
}
const peers: ReturnType<typeof fixture>[] = [];
const setup = () => { const f = fixture(); peers.push(f); return f; };
afterEach(() => { for (const f of peers.splice(0)) { f.peer.close(1001); f.socket.destroy(); } vi.useRealTimers(); });
const closeCode = (f: ReturnType<typeof fixture>) => f.sent.find((data) => (data[0] & 15) === 8)?.readUInt16BE(2);

describe("bounded WebSocket framing", () => {
  it("reassembles UTF-8 split across fragments and arbitrary TCP chunks with interleaved control frames", () => {
    const f = setup(), text = Buffer.from("审批 📱"), ping = masked("nonce", 9);
    const wire = Buffer.concat([masked(text.subarray(0, 1), 1, false), ping, masked(text.subarray(1, 5), 0, false), masked(text.subarray(5), 0)]);
    for (const byte of wire) f.peer.feed(Buffer.from([byte]));
    expect(f.messages).toEqual(["审批 📱"]);
    expect(f.sent[0]).toEqual(Buffer.concat([Buffer.from([138, 5]), Buffer.from("nonce")]));
    f.peer.feed(Buffer.concat([masked("first"), masked("second")]));
    expect(f.messages).toEqual(["审批 📱", "first", "second"]);
  });
  it("supports canonical 16-bit and 64-bit lengths up to exactly 64 KiB", () => {
    const f = setup();
    for (const length of [125, 126, 65535, 65536]) f.peer.feed(masked("a".repeat(length)));
    expect(f.messages.map((text) => text.length)).toEqual([125, 126, 65535, 65536]);
  });
  it.each([
    [Buffer.from([129, 1, 65]), 1002], // Unmasked.
    [Buffer.from([193, 128, 1, 2, 3, 4]), 1002], // RSV/compression.
    [masked("x", 3), 1002], [masked("x", 0), 1002], [masked("x", 9, false), 1002],
    [masked("x".repeat(126), 9), 1002], [masked("binary", 2), 1003],
    [masked(Buffer.from([0xc0, 0xaf])), 1007], [masked(Buffer.from([1]), 8), 1002],
    [masked(Buffer.from([3, 237]), 8), 1002], // Forbidden 1005.
    [masked(Buffer.from([3, 232, 0xff]), 8), 1007],
    [Buffer.from([129, 254, 0, 1, 1, 2, 3, 4, 0]), 1002], // Nonminimal.
    [Buffer.from([129, 255, 128, 0, 0, 0, 0, 0, 0, 0]), 1002],
    [Buffer.from([129, 255, 0, 0, 0, 0, 0, 1, 0, 1]), 1009],
  ])("rejects invalid framing %#", (wire, code) => {
    const f = setup(); f.peer.feed(wire); expect(closeCode(f)).toBe(code); expect(f.ended).toHaveBeenCalledOnce(); expect(f.messages).toEqual([]);
  });
  it("bounds the complete fragmented message and rejects a second text start", () => {
    const f = setup(); f.peer.feed(masked("a".repeat(40000), 1, false)); f.peer.feed(masked("b".repeat(30000), 0));
    expect(closeCode(f)).toBe(1009);
    const g = setup(); g.peer.feed(masked("a", 1, false)); g.peer.feed(masked("b")); expect(closeCode(g)).toBe(1002);
  });
  it("echoes an empty or valid close and dispatches no later messages", () => {
    const f = setup(); f.peer.feed(Buffer.concat([masked(Buffer.alloc(0), 8), masked("later")]));
    expect(f.sent[0]).toEqual(Buffer.from([136, 0])); expect(f.messages).toEqual([]);
    const g = setup(), payload = Buffer.from([3, 232, 98, 121, 101]); g.peer.feed(masked(payload, 8));
    expect(g.sent[0].subarray(2)).toEqual(payload);
  });
  it("closes a slow client instead of dropping a transcript payload", () => {
    const f = setup(); f.peer.send({ text: "x".repeat(16 * 1024 * 1024) }); expect(closeCode(f)).toBe(1013);
    const g = setup(); Object.defineProperty(g.socket, "writableLength", { get: () => 16 * 1024 * 1024 });
    g.peer.send({ text: "last" }); expect(closeCode(g)).toBe(1013);
  });
  it("accepts only its matching heartbeat pong and closes a missing pong", () => {
    vi.useFakeTimers(); const f = setup();
    vi.advanceTimersByTime(30000); const ping = f.sent[0].subarray(2);
    f.peer.feed(masked(ping, 10)); vi.advanceTimersByTime(15000); expect(f.peer.open).toBe(true);
    vi.advanceTimersByTime(15000); f.peer.feed(masked("wrong", 10)); vi.advanceTimersByTime(15000);
    expect(closeCode(f)).toBe(1001);
  });
});
