import { API_BASE } from "../gateway";
import { gatewayPath } from "../nativeAuthority";
import { Batcher, Pieces, bodyFrames, decodeFrames, type Frame } from "./frames";
import { RELAY_PROTOCOL, type RelaySocketLike, defaultRelaySocket, roomAddress } from "./room";
import { type RelayCrypto, type SealedChannel, phoneAccepts, phoneHello, roomKeys } from "./sealing";

/**
 * What `PhoneSocket` is given as the desktop's origin when the relay carries
 * it: the socket it asks for is then this, and the link takes nothing else.
 */
export const RELAY_LINK_ORIGIN = "synchord-relay://desktop";

export interface RelayLinkOptions {
  /** The relay's address, `https://synchord-relay.<account>.workers.dev`. */
  url: string;
  room: string;
  /**
   * The key it joins the room with: this phone's own, or, while pairing, the
   * key of the QR code it scanned (a phone paired before keys of their own
   * holds the room's one key).
   */
  secret: Uint8Array;
  crypto: RelayCrypto;
  connect?(url: string, protocols: string[]): RelaySocketLike;
  /** How long the link stays up with nothing open (30 s). */
  idleMs?: number;
  /** How long the relay and then the desktop have to answer a new connection (10 s). */
  answerMs?: number;
  /** How often an agreed link asks the relay whether it is there; two unanswered asks end it (20 s). */
  keepaliveMs?: number;
}

const CONNECTING = 0;
const OPEN = 1;
const CLOSING = 2;
const CLOSED = 3;
/** A socket message put back together from pieces: the gateway's largest reply, and some. */
const MAX_MESSAGE = 17 * 1024 * 1024;
/** Text goes into a `Response` as text: React Native's reads bytes as Latin-1. */
const TEXT = /^(?:text\/|application\/(?:[\w.+-]*\+)?json)/i;
const decoder = new TextDecoder();
const encoder = new TextEncoder();

interface Waiting {
  resolve(response: Response): void;
  reject(error: Error): void;
  status?: number;
  headers?: Record<string, string>;
  body: Uint8Array[];
}

/** One connection to the room: its channel once agreed, and what it carries. */
class Connection {
  channel?: SealedChannel;
  ended = false;
  /** An ask of the relay not answered yet: anything heard answers it. */
  unanswered = false;
  keepalive?: ReturnType<typeof setInterval>;
  inbound: Promise<void> = Promise.resolve();
  outbound: Promise<void> = Promise.resolve();
  readonly requests = new Map<number, Waiting>();
  readonly sockets = new Map<number, RelayedSocket>();
  /** A long message's pieces, by stream, until its last frame. */
  readonly pieces = new Map<number, Pieces>();
  batcher!: Batcher;
  constructor(readonly socket: RelaySocketLike) {}
}

/**
 * The phone's end of the relay: one WebSocket to the room, agreed with
 * the desktop by hello and welcome, carrying the gateway's API as sealed
 * streams. `fetch` and `makeSocket` stand in for the network's, so `Gateway`,
 * `pairDevice` and `PhoneSocket` work through it unchanged. It connects when
 * first asked, begins again with a new hello whenever the desktop or the relay
 * went away, and lets go when nothing has been open for a while.
 */
export class RelayLink {
  private current?: Connection;
  private opening?: Promise<Connection>;
  private keys?: Promise<{ joinToken: string; tunnelKey: Uint8Array }>;
  private nextStream = 1;
  private idle?: ReturnType<typeof setTimeout>;
  private closed = false;

  constructor(private readonly options: RelayLinkOptions) {}

  /** `fetch` for the gateway's API, as `Gateway` and `pairDevice` take it. */
  readonly fetch: typeof fetch = async (input, init = {}) => {
    const path = gatewayPath(typeof input === "string" ? input : input instanceof URL ? `${input.pathname}${input.search}` : new URL(input.url).pathname);
    const headers: Record<string, string> = {};
    new Headers(init.headers).forEach((value, name) => { headers[name.toLowerCase()] = value; });
    const body = bodyBytes(init.body);
    this.use();
    const connection = await this.connection();
    if (connection.ended) throw new Error("The relay connection closed.");
    const stream = this.nextStream++;
    return new Promise<Response>((resolve, reject) => {
      connection.requests.set(stream, { resolve, reject, body: [] });
      this.send(connection, [{ kind: "request", stream, method: (init.method ?? "GET").toUpperCase(), path, headers }, ...bodyFrames(stream, body)], true);
    });
  };

  /** A WebSocket for `PhoneSocket`: the gateway's event socket, carried as one stream. */
  readonly makeSocket = (url: string, protocols: string[]): WebSocket => {
    if (url !== `${RELAY_LINK_ORIGIN}${API_BASE}/ws`) throw new Error("The socket is outside the paired desktop gateway.");
    const stream = this.nextStream++;
    let carried: Connection | undefined;
    const socket = new RelayedSocket(
      (text) => { if (carried) this.send(carried, [{ kind: "text", stream, text }]); },
      (code, reason) => {
        if (!carried || carried.ended) return;
        carried.sockets.delete(stream);
        this.send(carried, [{ kind: "close", stream, code, reason }], true);
        this.check(carried);
      },
    );
    this.use();
    this.connection().then((connection) => {
      if (socket.readyState !== CONNECTING || connection.ended) { this.check(connection); if (connection.ended) socket.closed(1006, "The relay connection closed."); return; }
      carried = connection;
      connection.sockets.set(stream, socket);
      // It puts long messages back together, so the desktop may send them in pieces.
      this.send(connection, [{ kind: "socket", stream, path: `${API_BASE}/ws`, protocols, pieces: true }], true);
    }, (error: Error) => socket.closed(1006, error.message));
    return socket as unknown as WebSocket;
  };

  /** Let go of the relay: what is open ends, and nothing connects again. */
  close(): void {
    this.closed = true;
    this.use();
    if (this.current) this.end(this.current, new Error("The relay link is closed."));
  }

  private connection(): Promise<Connection> {
    if (this.closed) return Promise.reject(new Error("The relay link is closed."));
    if (this.current && !this.current.ended) return Promise.resolve(this.current);
    if (!this.opening) {
      const opening = this.open();
      this.opening = opening;
      const settled = () => { if (this.opening === opening) this.opening = undefined; };
      opening.then(settled, settled);
    }
    return this.opening;
  }

  private async open(): Promise<Connection> {
    const { crypto } = this.options;
    const { joinToken, tunnelKey } = await (this.keys ??= roomKeys(crypto, this.options.secret));
    if (this.closed) throw new Error("The relay link is closed.");
    const socket = (this.options.connect ?? defaultRelaySocket)(roomAddress(this.options.url, this.options.room, "phone"), [RELAY_PROTOCOL, `auth.${joinToken}`]);
    socket.binaryType = "arraybuffer";
    const connection = new Connection(socket);
    connection.batcher = new Batcher((record) => this.seal(connection, record));
    return new Promise<Connection>((resolve, reject) => {
      let nonce: Uint8Array | undefined;
      const fail = (error: Error) => { clearTimeout(timer); reject(error); this.end(connection, error); };
      const timer = setTimeout(() => fail(new Error("The desktop did not answer through the relay.")), this.options.answerMs ?? 10_000);
      socket.onopen = () => undefined;
      socket.onerror = () => undefined;
      socket.onclose = (event) => fail(new Error(event.reason ? `The relay closed the connection: ${event.reason}.` : "Could not reach the relay."));
      socket.onmessage = (event) => {
        if (connection.ended) return;
        connection.unanswered = false;
        if (typeof event.data === "string") {
          if (event.data === "pong") return;
          let said: { t?: unknown; online?: unknown } | undefined;
          try { said = JSON.parse(event.data) as typeof said; } catch { return; }
          if (said?.t !== "host") return;
          if (said.online === true && !nonce) {
            const first = phoneHello(crypto);
            nonce = first.nonce;
            socket.send(first.hello);
            return;
          }
          // The desktop left the room, or came back without this
          // connection's keys: either way the phone begins again.
          fail(new Error(said.online === true ? "The desktop reconnected to the relay." : "The desktop is not connected to the relay."));
          return;
        }
        const bytes = new Uint8Array(event.data);
        // Records are numbered: each is opened after the one before it.
        connection.inbound = connection.inbound.then(async () => {
          if (connection.ended) return;
          if (!connection.channel) {
            if (!nonce) throw new Error("The relay passed on something before the desktop's welcome.");
            connection.channel = await phoneAccepts(crypto, tunnelKey, nonce, bytes);
            if (this.closed) throw new Error("The relay link is closed.");
            clearTimeout(timer);
            this.agreed(connection);
            resolve(connection);
            return;
          }
          for (const frame of decodeFrames(await connection.channel.open(bytes))) this.frame(connection, frame);
        }).catch((error: unknown) => fail(error instanceof Error ? error : new Error(String(error))));
      };
    });
  }

  private agreed(connection: Connection): void {
    this.current = connection;
    connection.keepalive = setInterval(() => {
      if (connection.unanswered) { this.end(connection, new Error("The relay stopped answering.")); return; }
      connection.unanswered = true;
      try { connection.socket.send("ping"); } catch { /* closing */ }
    }, this.options.keepaliveMs ?? 20_000);
  }

  /** A connection is over: what it carried fails as a lost network would, and the next use connects anew. */
  private end(connection: Connection, error: Error): void {
    if (connection.ended) return;
    connection.ended = true;
    clearInterval(connection.keepalive);
    if (this.current === connection) this.current = undefined;
    try { connection.socket.close(1000, "done"); } catch { /* closed */ }
    for (const waiting of connection.requests.values()) waiting.reject(error);
    connection.requests.clear();
    for (const socket of connection.sockets.values()) socket.closed(1006, error.message);
    connection.sockets.clear();
  }

  private seal(connection: Connection, record: Uint8Array): void {
    // Sent in the order sealed: the desktop opens record n only after n - 1.
    connection.outbound = connection.outbound.then(async () => {
      if (connection.ended || !connection.channel) return;
      const sealed = await connection.channel.seal(record);
      if (!connection.ended) connection.socket.send(sealed);
    }).catch((error: unknown) => this.end(connection, error instanceof Error ? error : new Error(String(error))));
  }

  private send(connection: Connection, frames: Frame[], now = false): void {
    if (connection.ended) return;
    for (const frame of frames) connection.batcher.push(frame);
    if (now) connection.batcher.flush();
  }

  private frame(connection: Connection, frame: Frame): void {
    const waiting = connection.requests.get(frame.stream);
    const socket = connection.sockets.get(frame.stream);
    switch (frame.kind) {
      case "response":
        if (waiting) { waiting.status = frame.status; waiting.headers = frame.headers; }
        return;
      case "body":
        waiting?.body.push(frame.bytes);
        return;
      case "end":
        if (!waiting) return;
        connection.requests.delete(frame.stream);
        try { waiting.resolve(answer(waiting)); } catch (error) { waiting.reject(error instanceof Error ? error : new Error(String(error))); }
        this.check(connection);
        return;
      case "reset":
        if (waiting) { connection.requests.delete(frame.stream); waiting.reject(new Error(frame.message)); }
        if (socket) { connection.sockets.delete(frame.stream); socket.closed(1011, frame.message); }
        this.check(connection);
        return;
      case "socketOpen":
        socket?.opened(frame.protocol);
        return;
      case "more": {
        if (!socket) return;
        let pieces = connection.pieces.get(frame.stream);
        if (!pieces) { pieces = new Pieces(MAX_MESSAGE); connection.pieces.set(frame.stream, pieces); }
        try { pieces.add(frame.bytes); }
        catch {
          connection.pieces.delete(frame.stream);
          connection.sockets.delete(frame.stream);
          this.send(connection, [{ kind: "close", stream: frame.stream, code: 1009, reason: "The message is too large." }], true);
          socket.closed(1009, "The message is too large.");
          this.check(connection);
        }
        return;
      }
      case "text": {
        const pieces = connection.pieces.get(frame.stream);
        connection.pieces.delete(frame.stream);
        socket?.received(pieces ? pieces.end(frame.text) : frame.text);
        return;
      }
      case "close":
        connection.pieces.delete(frame.stream);
        if (!socket) return;
        connection.sockets.delete(frame.stream);
        socket.closed(frame.code, frame.reason);
        this.check(connection);
        return;
      default:
        // A request or a socket is the phone's to open, never the desktop's.
        return;
    }
  }

  private use(): void {
    clearTimeout(this.idle);
    this.idle = undefined;
  }

  /** With nothing open, the connection goes after a while; any use keeps it. */
  private check(connection: Connection): void {
    if (connection.ended || connection.requests.size > 0 || connection.sockets.size > 0) return;
    this.use();
    this.idle = setTimeout(() => {
      if (connection.requests.size === 0 && connection.sockets.size === 0) this.end(connection, new Error("The relay connection was idle."));
    }, this.options.idleMs ?? 30_000);
  }
}

function bodyBytes(body: RequestInit["body"]): Uint8Array {
  if (body === undefined || body === null) return new Uint8Array(0);
  if (typeof body === "string") return encoder.encode(body);
  if (body instanceof ArrayBuffer) return new Uint8Array(body);
  if (ArrayBuffer.isView(body)) return new Uint8Array(body.buffer, body.byteOffset, body.byteLength);
  throw new Error("Only text and bytes cross the relay.");
}

function answer(waiting: Waiting): Response {
  if (waiting.status === undefined) throw new Error("The desktop's answer was cut short.");
  const bytes = new Uint8Array(waiting.body.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of waiting.body) { bytes.set(part, at); at += part.length; }
  const headers = waiting.headers ?? {};
  const empty = waiting.status === 204 || waiting.status === 205 || waiting.status === 304;
  const body = empty ? null : TEXT.test(headers["content-type"] ?? "") ? decoder.decode(bytes) : bytes.buffer;
  return new Response(body, { status: waiting.status, headers });
}

/**
 * The part of a WebSocket that `PhoneSocket` uses, for the gateway's event
 * socket carried as a stream: open when the desktop's gateway accepted it,
 * its texts as messages, and closed as the gateway closed it or as the link
 * was lost (1006, as a lost network reads).
 */
class RelayedSocket {
  readonly CONNECTING = CONNECTING;
  readonly OPEN = OPEN;
  readonly CLOSING = CLOSING;
  readonly CLOSED = CLOSED;
  readyState = CONNECTING;
  protocol = "";
  binaryType = "blob";
  bufferedAmount = 0;
  onopen: ((event: object) => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: ((event: { code: number; reason: string; wasClean: boolean }) => void) | null = null;
  onerror: ((event: object) => void) | null = null;

  constructor(private readonly sendText: (text: string) => void, private readonly closeStream: (code: number, reason: string) => void) {}

  send(data: string): void {
    if (this.readyState !== OPEN) throw new Error("The socket is not open.");
    this.sendText(String(data));
  }

  close(code = 1000, reason = ""): void {
    if (this.readyState >= CLOSING) return;
    this.closeStream(code, reason);
    // As a WebSocket says it, after the call has returned.
    this.readyState = CLOSING;
    setTimeout(() => this.closed(code, reason), 0);
  }

  opened(protocol: string): void {
    if (this.readyState !== CONNECTING) return;
    this.readyState = OPEN;
    this.protocol = protocol;
    this.onopen?.({});
  }

  received(text: string): void {
    if (this.readyState === OPEN) this.onmessage?.({ data: text });
  }

  closed(code: number, reason: string): void {
    if (this.readyState === CLOSED) return;
    this.readyState = CLOSED;
    this.onclose?.({ code, reason, wasClean: code !== 1006 });
  }
}
