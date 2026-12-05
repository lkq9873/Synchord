/**
 * The Synchord wire format, as the desktop host has to speak it.
 *
 * This is a port of `synchord-protocol`'s transport, not a new protocol: the
 * same newline-delimited JSON-RPC 2.0 frames, the same 16 MiB ceiling, the same
 * `\r` tolerance and the same refusal to accept a frame that is not UTF-8.
 * `agentd` is unchanged and does not know which host is on the other end, so
 * anything this file gets wrong shows up as a session that half-works.
 *
 * Nothing here imports Electron or Node, so the framing can be tested against
 * byte sequences directly -- including the ones a real pipe produces and a
 * hand-written test usually does not: a frame split mid-character, a frame
 * split mid-line, and a frame that is simply too big.
 */
export type RpcId = number | string;

export const JSON_RPC_VERSION = "2.0";
export const METHOD_NOT_FOUND = -32601;
export const INTERNAL_ERROR = -32603;

/** The same ceiling `synchord-protocol` enforces on a single frame. */
export const MAX_RPC_FRAME_BYTES = 16 * 1024 * 1024;

export interface RpcRequest {
  jsonrpc: string;
  id: RpcId;
  method: string;
  params: unknown;
}

export interface RpcNotification {
  jsonrpc: string;
  method: string;
  params: unknown;
}

export interface RpcErrorBody {
  code: number;
  message: string;
  data?: unknown;
}

/**
 * The service a frame says it came from:
 * `agentd` stamps every frame it writes with its durable service and this
 * run's instance, and a strict connection refuses one that names another.
 * Kept as received, unchecked here: whether it is the right one is the
 * connection's to say.
 */
export interface RpcScope {
  serviceScope?: unknown;
}

export type RpcMessage = RpcScope & (
  | { kind: "request"; request: RpcRequest }
  | { kind: "notification"; notification: RpcNotification }
  | { kind: "success"; id: RpcId; result: unknown }
  | { kind: "error"; id: RpcId; error: RpcErrorBody });

export class RpcDecodeError extends Error {}

function isRpcId(value: unknown): value is RpcId {
  return typeof value === "number" || typeof value === "string";
}

/**
 * Classify one frame the way `synchord-protocol`'s untagged enum does.
 *
 * serde tries Request, Notification, Success, then Error, and the first that
 * fits wins -- so a frame carrying both `id` and `method` is a request, and one
 * carrying `method` alone is a notification. Getting that order wrong would
 * turn a reverse approval request into a notification nobody answers.
 */
export function decodeMessage(line: string): RpcMessage {
  let value: unknown;
  try {
    value = JSON.parse(line);
  } catch (error) {
    throw new RpcDecodeError(`RPC frame is not JSON: ${(error as Error).message}`);
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new RpcDecodeError("RPC frame is not a JSON-RPC message");
  }
  const frame = value as Record<string, unknown>;
  const version = frame.jsonrpc;
  if (version !== JSON_RPC_VERSION) {
    throw new RpcDecodeError(`unsupported JSON-RPC version ${JSON.stringify(version ?? null)}`);
  }
  const scope: RpcScope = "serviceScope" in frame ? { serviceScope: frame.serviceScope } : {};
  if (typeof frame.method === "string" && isRpcId(frame.id)) {
    return {
      kind: "request",
      request: { jsonrpc: JSON_RPC_VERSION, id: frame.id, method: frame.method, params: frame.params ?? null },
      ...scope,
    };
  }
  if (typeof frame.method === "string") {
    return {
      kind: "notification",
      notification: { jsonrpc: JSON_RPC_VERSION, method: frame.method, params: frame.params ?? null },
      ...scope,
    };
  }
  if (isRpcId(frame.id) && "result" in frame) {
    return { kind: "success", id: frame.id, result: frame.result, ...scope };
  }
  if (isRpcId(frame.id) && typeof frame.error === "object" && frame.error !== null) {
    const body = frame.error as Record<string, unknown>;
    return {
      kind: "error",
      id: frame.id,
      error: {
        code: typeof body.code === "number" ? body.code : INTERNAL_ERROR,
        message: typeof body.message === "string" ? body.message : "unspecified RPC error",
        data: body.data,
      },
      ...scope,
    };
  }
  throw new RpcDecodeError("RPC frame is neither a request, notification nor response");
}

export function encodeMessage(message: unknown): string {
  return `${JSON.stringify(message)}\n`;
}

/**
 * Turn a byte stream into frames.
 *
 * A pipe hands over whatever happened to be buffered, so a frame arrives in
 * pieces and several frames arrive together. Bytes are accumulated until the
 * newline and only then decoded, which is also what makes a multi-byte
 * character split across two chunks a non-event rather than a mojibake bug.
 */
export class FrameReader {
  private pending: Buffer[] = [];
  private pendingBytes = 0;
  private readonly decoder = new TextDecoder("utf-8", { fatal: true });

  constructor(private readonly maximum = MAX_RPC_FRAME_BYTES) {}

  /**
   * Feed one chunk and return the complete frames it produced.
   *
   * An oversized frame throws, exactly as the Rust reader errors rather than
   * growing without bound. The caller treats that as a protocol error and the
   * connection ends, because there is no way to resynchronise on a stream whose
   * frame boundary was never reached.
   */
  push(chunk: Buffer): string[] {
    const frames: string[] = [];
    let offset = 0;
    while (offset < chunk.length) {
      const newline = chunk.indexOf(0x0a, offset);
      const end = newline === -1 ? chunk.length : newline;
      const contentLength = end - offset;
      if (this.pendingBytes + contentLength > this.maximum) {
        this.reset();
        throw new RpcDecodeError(`RPC frame exceeds the ${this.maximum}-byte limit`);
      }
      if (contentLength > 0) {
        this.pending.push(chunk.subarray(offset, end));
        this.pendingBytes += contentLength;
      }
      if (newline === -1) break;
      frames.push(this.take());
      offset = end + 1;
    }
    return frames;
  }

  /** Whatever is left when the stream ends, if it is a whole frame's worth. */
  flush(): string[] {
    return this.pendingBytes > 0 ? [this.take()] : [];
  }

  private take(): string {
    const bytes = Buffer.concat(this.pending, this.pendingBytes);
    this.reset();
    const trimmed = bytes.length > 0 && bytes[bytes.length - 1] === 0x0d ? bytes.subarray(0, bytes.length - 1) : bytes;
    try {
      return this.decoder.decode(trimmed);
    } catch (error) {
      throw new RpcDecodeError(`RPC frame is not UTF-8: ${(error as Error).message}`);
    }
  }

  private reset(): void {
    this.pending = [];
    this.pendingBytes = 0;
  }
}
