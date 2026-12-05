import { randomBytes } from "node:crypto";
import { request } from "node:http";
import type { Duplex } from "node:stream";

/**
 * A WebSocket client of the desktop's own phone gateway on loopback, for the
 * relay tunnel: the gateway admits a socket by its origin, which a WebSocket
 * object cannot set, so this speaks RFC 6455's client side itself -- masked
 * frames out, text, close and ping in.
 */
export class LoopbackSocket {
  private input = Buffer.alloc(0);
  private fragments: Buffer[] = [];
  private closed = false;
  /** What arrived before anyone listened: the gateway greets a socket in the same packet that opens it. */
  private early: string[] = [];
  private ended?: [number, string];
  private textHandler?: (text: string) => void;
  private closeHandler?: (code: number, reason: string) => void;

  set onText(handler: (text: string) => void) {
    this.textHandler = handler;
    for (const text of this.early.splice(0)) handler(text);
  }
  set onClose(handler: (code: number, reason: string) => void) {
    this.closeHandler = handler;
    if (this.ended) handler(...this.ended);
  }

  private constructor(private readonly socket: Duplex, readonly protocol: string) {
    socket.on("data", (chunk: Buffer) => this.feed(chunk));
    socket.on("close", () => this.finish(1006, ""));
    socket.on("error", () => this.finish(1006, ""));
  }

  /** Opens `path` on the gateway; refused with the gateway's status when it does not switch protocols. */
  static open(port: number, path: string, protocols: string[], origin: string): Promise<LoopbackSocket> {
    return new Promise((resolve, reject) => {
      const outgoing = request({ host: "127.0.0.1", port, path, method: "GET", headers: {
        Host: `127.0.0.1:${port}`, Origin: origin, Connection: "Upgrade", Upgrade: "websocket",
        "Sec-WebSocket-Version": "13", "Sec-WebSocket-Key": randomBytes(16).toString("base64"),
        "Sec-WebSocket-Protocol": protocols.join(", "),
      } });
      outgoing.on("upgrade", (response, socket, head) => {
        const opened = new LoopbackSocket(socket, String(response.headers["sec-websocket-protocol"] ?? ""));
        if (head.length) opened.feed(head);
        resolve(opened);
      });
      outgoing.on("response", (response) => { response.resume(); reject(new Error(`The gateway refused the socket (${response.statusCode}).`)); });
      outgoing.on("error", reject);
      outgoing.end();
    });
  }

  send(text: string): void { this.write(1, Buffer.from(text, "utf8")); }

  close(code = 1000, reason = ""): void {
    if (this.closed) return;
    const reasonBytes = Buffer.from(reason, "utf8").subarray(0, 120);
    const payload = Buffer.alloc(2 + reasonBytes.length);
    payload.writeUInt16BE(code, 0);
    reasonBytes.copy(payload, 2);
    this.write(8, payload);
    this.socket.end();
    this.finish(code, reason);
  }

  private write(opcode: number, payload: Buffer): void {
    if (this.closed) return;
    const mask = randomBytes(4);
    const size = payload.length;
    const header = Buffer.alloc(size < 126 ? 2 : size <= 65535 ? 4 : 10);
    header[0] = 0x80 | opcode;
    header[1] = 0x80 | (size < 126 ? size : size <= 65535 ? 126 : 127);
    if (header.length === 4) header.writeUInt16BE(size, 2);
    if (header.length === 10) header.writeBigUInt64BE(BigInt(size), 2);
    const masked = Buffer.from(payload);
    for (let index = 0; index < masked.length; index += 1) masked[index] ^= mask[index % 4];
    this.socket.write(Buffer.concat([header, mask, masked]));
  }

  private feed(chunk: Buffer): void {
    this.input = Buffer.concat([this.input, chunk]);
    for (;;) {
      if (this.input.length < 2) return;
      const fin = (this.input[0] & 0x80) !== 0, opcode = this.input[0] & 0x0f;
      let size = this.input[1] & 0x7f, at = 2;
      if (size === 126) { if (this.input.length < 4) return; size = this.input.readUInt16BE(2); at = 4; }
      else if (size === 127) { if (this.input.length < 10) return; size = Number(this.input.readBigUInt64BE(2)); at = 10; }
      if (this.input.length < at + size) return;
      const payload = this.input.subarray(at, at + size);
      this.input = this.input.subarray(at + size);
      if (opcode === 9) this.write(10, Buffer.from(payload));
      else if (opcode === 8) {
        const code = payload.length >= 2 ? payload.readUInt16BE(0) : 1005;
        this.socket.end();
        this.finish(code, payload.subarray(2).toString("utf8"));
        return;
      } else if (opcode === 1 || opcode === 0) {
        this.fragments.push(Buffer.from(payload));
        if (fin) {
          const text = Buffer.concat(this.fragments).toString("utf8");
          this.fragments = [];
          if (this.textHandler) this.textHandler(text); else this.early.push(text);
        }
      }
    }
  }

  private finish(code: number, reason: string): void {
    if (this.closed) return;
    this.closed = true;
    this.ended = [code, reason];
    this.closeHandler?.(code, reason);
  }
}
