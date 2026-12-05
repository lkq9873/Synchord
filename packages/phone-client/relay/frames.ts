/**
 * What travels inside the sealed records: the phone's requests and its one
 * event socket to the desktop's gateway, as numbered streams. A record holds
 * as many frames as are ready, because the relay's free plan counts every
 * WebSocket message against its 100,000 requests a day (Cloudflare): a busy phone's
 * events go in batches, not one message each.
 */

export type Frame =
  /** A request to the gateway; its body follows as `body` frames and `end`. */
  | { kind: "request"; stream: number; method: string; path: string; headers: Record<string, string> }
  | { kind: "body"; stream: number; bytes: Uint8Array }
  | { kind: "end"; stream: number }
  /** The gateway's answer to a request; its body follows the same way. */
  | { kind: "response"; stream: number; status: number; headers: Record<string, string> }
  /**
   * The phone's event socket, opened on the gateway with these subprotocols.
   * `pieces`: the phone puts a long message back together from `more` frames.
   */
  | { kind: "socket"; stream: number; path: string; protocols: string[]; pieces?: boolean }
  | { kind: "socketOpen"; stream: number; protocol: string }
  | { kind: "text"; stream: number; text: string }
  /**
   * A piece of a socket message too long for one record, its UTF-8 bytes;
   * the message ends with the next `text` frame of the stream, whose text
   * follows them.
   */
  | { kind: "more"; stream: number; bytes: Uint8Array }
  | { kind: "close"; stream: number; code: number; reason: string }
  /** A stream given up: what failed, said once. */
  | { kind: "reset"; stream: number; message: string };

const KINDS = ["request", "body", "end", "response", "socket", "socketOpen", "text", "close", "reset", "more"] as const;
/** A body is cut into pieces this large, so that no record grows past the bound below. */
export const CHUNK = 48 * 1024;
/** A record's frames, at most; well under the relay's 1 MiB a message. */
export const MAX_RECORD = 60 * 1024;

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true });

function payload(frame: Frame): Uint8Array {
  switch (frame.kind) {
    case "body": case "more": return frame.bytes;
    case "end": return new Uint8Array(0);
    case "text": return encoder.encode(frame.text);
    case "request": return encoder.encode(JSON.stringify({ method: frame.method, path: frame.path, headers: frame.headers }));
    case "response": return encoder.encode(JSON.stringify({ status: frame.status, headers: frame.headers }));
    case "socket": return encoder.encode(JSON.stringify({ path: frame.path, protocols: frame.protocols, ...(frame.pieces ? { pieces: true } : {}) }));
    case "socketOpen": return encoder.encode(JSON.stringify({ protocol: frame.protocol }));
    case "close": return encoder.encode(JSON.stringify({ code: frame.code, reason: frame.reason }));
    case "reset": return encoder.encode(JSON.stringify({ message: frame.message }));
  }
}

/** One frame's size inside a record. */
export function frameSize(frame: Frame): number {
  return 9 + payload(frame).length;
}

/** Frames as one record's contents: each its kind, stream, length and payload. */
export function encodeFrames(frames: readonly Frame[]): Uint8Array {
  const parts = frames.map((frame) => ({ frame, bytes: payload(frame) }));
  const out = new Uint8Array(parts.reduce((sum, part) => sum + 9 + part.bytes.length, 0));
  const view = new DataView(out.buffer);
  let at = 0;
  for (const { frame, bytes } of parts) {
    out[at] = KINDS.indexOf(frame.kind);
    view.setUint32(at + 1, frame.stream);
    view.setUint32(at + 5, bytes.length);
    out.set(bytes, at + 9);
    at += 9 + bytes.length;
  }
  return out;
}

/** A record's frames; anything malformed throws, and the channel ends with it. */
export function decodeFrames(record: Uint8Array): Frame[] {
  const view = new DataView(record.buffer, record.byteOffset, record.byteLength);
  const frames: Frame[] = [];
  for (let at = 0; at < record.length;) {
    if (at + 9 > record.length) throw new Error("A frame's header is cut short");
    const kind = KINDS[record[at]];
    const stream = view.getUint32(at + 1);
    const length = view.getUint32(at + 5);
    if (!kind || at + 9 + length > record.length) throw new Error("A malformed frame");
    const bytes = record.slice(at + 9, at + 9 + length);
    at += 9 + length;
    const json = () => JSON.parse(decoder.decode(bytes)) as Record<string, unknown>;
    switch (kind) {
      case "body": case "more": frames.push({ kind, stream, bytes }); break;
      case "end": frames.push({ kind, stream }); break;
      case "text": frames.push({ kind, stream, text: decoder.decode(bytes) }); break;
      case "request": { const v = json(); frames.push({ kind, stream, method: String(v.method), path: String(v.path), headers: headers(v.headers) }); break; }
      case "response": { const v = json(); frames.push({ kind, stream, status: Number(v.status), headers: headers(v.headers) }); break; }
      case "socket": { const v = json(); frames.push({ kind, stream, path: String(v.path), protocols: Array.isArray(v.protocols) ? v.protocols.map(String) : [], ...(v.pieces === true ? { pieces: true } : {}) }); break; }
      case "socketOpen": { const v = json(); frames.push({ kind, stream, protocol: String(v.protocol ?? "") }); break; }
      case "close": { const v = json(); frames.push({ kind, stream, code: Number(v.code), reason: String(v.reason ?? "") }); break; }
      case "reset": { const v = json(); frames.push({ kind, stream, message: String(v.message ?? "") }); break; }
    }
  }
  return frames;
}

function headers(value: unknown): Record<string, string> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {};
  return Object.fromEntries(Object.entries(value).filter(([, item]) => typeof item === "string")) as Record<string, string>;
}

/** A body as frames: its pieces, then its end. */
export function bodyFrames(stream: number, bytes: Uint8Array): Frame[] {
  const frames: Frame[] = [];
  for (let at = 0; at < bytes.length; at += CHUNK) frames.push({ kind: "body", stream, bytes: bytes.slice(at, at + CHUNK) });
  frames.push({ kind: "end", stream });
  return frames;
}

/** A socket message as frames: itself, or, longer than `limit`, its pieces and then an empty text that ends it. */
export function textFrames(stream: number, text: string, limit: number): Frame[] {
  const whole: Frame = { kind: "text", stream, text };
  if (frameSize(whole) <= limit) return [whole];
  const bytes = encoder.encode(text);
  const frames: Frame[] = [];
  for (let at = 0; at < bytes.length; at += CHUNK) frames.push({ kind: "more", stream, bytes: bytes.slice(at, at + CHUNK) });
  frames.push({ kind: "text", stream, text: "" });
  return frames;
}

/**
 * A socket message's pieces put back together, for one stream: `more` adds a
 * piece, `text` ends the message. Bounded: a message past `limit` bytes
 * throws, and the socket ends with it.
 */
export class Pieces {
  private parts: Uint8Array[] = [];
  private size = 0;
  constructor(private readonly limit: number) {}
  add(bytes: Uint8Array): void {
    this.size += bytes.length;
    if (this.size > this.limit) { this.parts = []; this.size = 0; throw new Error("The message is too large."); }
    this.parts.push(bytes);
  }
  /** The whole message, with the ending frame's text after the pieces. */
  end(text: string): string {
    if (this.parts.length === 0) return text;
    const bytes = new Uint8Array(this.size);
    let at = 0;
    for (const part of this.parts) { bytes.set(part, at); at += part.length; }
    this.parts = []; this.size = 0;
    return decoder.decode(bytes) + text;
  }
}

/**
 * Gathers frames into records: what is pushed within `delayMs` of the first
 * frame waiting goes as one record, cut wherever it would pass `MAX_RECORD`.
 * `flush` sends what waits at once (a request's last frame need not wait).
 */
export class Batcher {
  private waiting: Frame[] = [];
  private size = 0;
  private timer?: ReturnType<typeof setTimeout>;

  constructor(private readonly send: (record: Uint8Array) => void, private readonly delayMs = 40) {}

  push(frame: Frame): void {
    const size = frameSize(frame);
    if (this.waiting.length > 0 && this.size + size > MAX_RECORD) this.flush();
    this.waiting.push(frame);
    this.size += size;
    if (this.size >= MAX_RECORD) { this.flush(); return; }
    this.timer ??= setTimeout(() => this.flush(), this.delayMs);
  }

  flush(): void {
    if (this.timer !== undefined) { clearTimeout(this.timer); this.timer = undefined; }
    if (this.waiting.length === 0) return;
    const frames = this.waiting;
    this.waiting = [];
    this.size = 0;
    this.send(encodeFrames(frames));
  }
}
