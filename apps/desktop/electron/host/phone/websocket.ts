import { createHash, randomBytes } from "node:crypto";
import type { IncomingMessage } from "node:http";
import type { Duplex } from "node:stream";
import { singleHeader } from "./http";
import { PhoneError } from "./policy";
import { BODY_LIMIT } from "./http";
import { REPLY_LIMIT } from "./rpc";

export function websocketHandshake(request: IncomingMessage): { accept: string; ticket: string } {
  const key = singleHeader(request, "sec-websocket-key");
  const protocols = singleHeader(request, "sec-websocket-protocol")?.split(",").map((p) => p.trim());
  const connection = singleHeader(request, "connection")?.toLowerCase().split(",").map((p) => p.trim());
  if (request.method !== "GET" || request.httpVersion !== "1.1"
    || singleHeader(request, "upgrade")?.toLowerCase() !== "websocket" || !connection?.includes("upgrade")
    || singleHeader(request, "sec-websocket-version") !== "13" || !key
    || !/^[A-Za-z0-9+/]{22}==$/.test(key) || Buffer.from(key, "base64").length !== 16
    || Buffer.from(key, "base64").toString("base64") !== key
    || !protocols || protocols.length !== 2 || protocols[0] !== "synchord.phone.v1"
    || !/^auth\.[A-Za-z0-9_-]{43}$/.test(protocols[1])
    || request.headers["transfer-encoding"] || Number(request.headers["content-length"] ?? 0) !== 0) {
    throw new PhoneError(400, "invalid_request", "Invalid phone WebSocket handshake.");
  }
  // Browsers offer compression automatically. Negotiate no extensions; reject
  // every RSV bit in the frame parser, including compressed client frames.
  return { ticket: protocols[1].slice(5), accept: createHash("sha1").update(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64") };
}

function frame(opcode: number, payload: Buffer): Buffer {
  const size = payload.length;
  const header = Buffer.alloc(size < 126 ? 2 : size <= 65535 ? 4 : 10);
  header[0] = 0x80 | opcode;
  header[1] = size < 126 ? size : size <= 65535 ? 126 : 127;
  if (header.length === 4) header.writeUInt16BE(size, 2);
  if (header.length === 10) header.writeBigUInt64BE(BigInt(size), 2);
  return Buffer.concat([header, payload]);
}
const validClose = (code: number) => (code >= 1000 && code <= 1014 && ![1004, 1005, 1006].includes(code)) || (code >= 3000 && code <= 4999);

/** RFC 6455 text/control frames with bounded fragmentation and backpressure. */
export class PhoneWebSocket {
  private input: Buffer = Buffer.alloc(0);
  private fragments: Buffer | undefined;
  private fragmentBytes = 0;
  private closing = false;
  private finished = false;
  private readonly heartbeat: ReturnType<typeof setInterval>;
  private pongTimeout: ReturnType<typeof setTimeout> | undefined;
  private closeTimeout: ReturnType<typeof setTimeout> | undefined;
  private ping: Buffer | undefined;

  constructor(private readonly socket: Duplex, private readonly message: (text: string) => void,
    private readonly ended: () => void, timing = { pingMs: 30_000, pongMs: 15_000 }) {
    socket.on("data", (chunk: Buffer) => this.feed(chunk));
    socket.on("error", () => { socket.destroy(); this.finish(); });
    socket.once("end", () => { socket.destroy(); this.finish(); });
    socket.once("close", () => this.finish());
    this.heartbeat = setInterval(() => {
      if (this.closing || this.ping) return;
      this.ping = randomBytes(4); this.write(9, this.ping);
      this.pongTimeout = setTimeout(() => this.close(1001, "Heartbeat timed out."), timing.pongMs);
      this.pongTimeout.unref();
    }, timing.pingMs);
    this.heartbeat.unref();
  }
  get bufferedBytes(): number { return this.socket.writableLength; }
  get open(): boolean { return !this.closing && !this.socket.destroyed; }
  send(value: unknown): void {
    if (!this.open) return;
    const payload = Buffer.from(JSON.stringify(value));
    this.write(1, payload);
  }
  private write(opcode: number, payload: Buffer): void {
    if (!this.open) return;
    if (this.socket.writableLength + payload.length + 10 > REPLY_LIMIT) {
      this.close(1013, "Slow client. Resynchronize history."); return;
    }
    this.socket.write(frame(opcode, payload));
  }
  close(code: number, reason = ""): void {
    if (this.closing) return;
    this.closing = true;
    this.input = Buffer.alloc(0); this.fragments = undefined;
    clearInterval(this.heartbeat); clearTimeout(this.pongTimeout);
    const payload = Buffer.alloc(2 + Buffer.byteLength(reason));
    payload.writeUInt16BE(code); payload.write(reason, 2);
    this.socket.end(frame(8, payload));
    this.closeTimeout = setTimeout(() => this.socket.destroy(), 1000);
    this.closeTimeout.unref();
    this.finish();
  }
  private finish(): void {
    if (this.finished) return;
    this.finished = true;
    clearInterval(this.heartbeat); clearTimeout(this.pongTimeout);
    if (this.socket.destroyed) clearTimeout(this.closeTimeout);
    this.ended();
  }
  feed(chunk: Buffer): void {
    if (!this.open) return;
    this.input = this.input.length ? Buffer.concat([this.input, chunk]) : chunk;
    while (this.open && this.input.length >= 2) {
      const first = this.input[0], second = this.input[1];
      const fin = Boolean(first & 128), opcode = first & 15;
      const control = opcode >= 8;
      if (first & 0x70 || !(second & 128) || ![0, 1, 2, 8, 9, 10].includes(opcode)
        || (control && (!fin || (second & 127) > 125))) { this.close(1002, "Invalid WebSocket frame."); return; }
      let size = second & 127, offset = 2;
      if (size === 126) {
        if (this.input.length < 4) return;
        size = this.input.readUInt16BE(2); offset = 4;
        if (size < 126) { this.close(1002, "Nonminimal frame length."); return; }
      } else if (size === 127) {
        if (this.input.length < 10) return;
        const length = this.input.readBigUInt64BE(2); offset = 10;
        if (length & (1n << 63n) || length <= 65535n) { this.close(1002, "Invalid frame length."); return; }
        if (length > BigInt(BODY_LIMIT)) { this.close(1009, "Message exceeds 64 KiB."); return; }
        size = Number(length);
      }
      if (size > BODY_LIMIT || (!control && this.fragmentBytes + size > BODY_LIMIT)) { this.close(1009, "Message exceeds 64 KiB."); return; }
      if (this.input.length < offset + 4 + size) return;
      const mask = this.input.subarray(offset, offset + 4);
      const payload = Buffer.from(this.input.subarray(offset + 4, offset + 4 + size));
      this.input = this.input.subarray(offset + 4 + size);
      for (let i = 0; i < size; i++) payload[i] ^= mask[i & 3];
      if (opcode === 8) {
        if (size === 1 || (size >= 2 && !validClose(payload.readUInt16BE(0)))) { this.close(1002, "Invalid close code."); return; }
        try { new TextDecoder("utf-8", { fatal: true }).decode(payload.subarray(2)); }
        catch { this.close(1007, "Invalid UTF-8."); return; }
        // Echo an empty close as empty, rather than emitting forbidden 1005.
        this.closing = true; this.socket.end(frame(8, payload));
        this.closeTimeout = setTimeout(() => this.socket.destroy(), 1000); this.closeTimeout.unref(); this.finish(); return;
      }
      if (opcode === 9) { this.write(10, payload); continue; }
      if (opcode === 10) {
        if (this.ping?.equals(payload)) { this.ping = undefined; clearTimeout(this.pongTimeout); }
        continue;
      }
      if (opcode === 2) { this.close(1003, "Binary messages are not supported."); return; }
      if ((opcode === 0 && !this.fragments) || (opcode === 1 && this.fragments)) { this.close(1002, "Invalid fragmentation."); return; }
      if (!fin) {
        this.fragments ??= Buffer.alloc(BODY_LIMIT); payload.copy(this.fragments, this.fragmentBytes); this.fragmentBytes += size; continue;
      }
      if (this.fragments) payload.copy(this.fragments, this.fragmentBytes);
      const bytes = this.fragments ? this.fragments.subarray(0, this.fragmentBytes + size) : payload;
      this.fragments = undefined; this.fragmentBytes = 0;
      try { this.message(new TextDecoder("utf-8", { fatal: true }).decode(bytes)); }
      catch { this.close(1007, "Invalid UTF-8 or message."); return; }
    }
  }
}
