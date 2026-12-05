import { request } from "node:http";
import { randomBytes } from "node:crypto";
import { request as secureRequest } from "node:https";

import { Batcher, bodyFrames, decodeFrames, textFrames, type Frame } from "../../../../../packages/phone-client/relay/frames";
import { RELAY_DATA, RELAY_PROTOCOL, type RelaySocketLike, defaultRelaySocket, roomAddress } from "../../../../../packages/phone-client/relay/room";
import { type RelayCrypto, type SealedChannel, base64url, desktopWelcome, roomKeys } from "../../../../../packages/phone-client/relay/sealing";
import { RELAY_ORIGIN, RPC_BODY } from "../phone/http";
import { LoopbackSocket } from "./loopbackSocket";

export type RelayTunnelState = "connecting" | "connected" | "offline" | "stopped";

/**
 * A key phones join the room with (one key for every phone,
 * in every QR code, outlived a revoked phone and a code that ran out).
 * `device`: a paired phone's own, for everything; `pairing`: one pairing
 * code's, while the code lasts, for pairing and the new phone's own key;
 * `legacy`: the room's one key from before, held by phones that paired then,
 * for checking their desktop and fetching their own key.
 */
export interface RelayKey {
  kind: "device" | "pairing" | "legacy";
  secret: Uint8Array;
  deviceId?: string;
}

/** What each kind of key opens on the gateway, beside a phone's own key, which opens all. */
const OPENS: Record<"pairing" | "legacy", readonly string[]> = {
  pairing: ["POST /phone/api/v1/pair", "POST /phone/api/v1/relay-key"],
  legacy: ["GET /phone/api/v1/bootstrap", "POST /phone/api/v1/relay-key"],
};
/** Phones one key may have in the room at once. */
const PLACES: Record<RelayKey["kind"], number> = { device: 4, pairing: 2, legacy: 2 };
/** How long the relay has to say it took the keys. */
const KEYS_MS = 5_000;

interface Entry { kind: RelayKey["kind"]; deviceId?: string; joinHash: string; tunnelKey: Uint8Array }

export interface RelayTunnelOptions {
  /** The relay's address, `https://synchord-relay.<account>.workers.dev`. */
  url: string;
  room: string;
  /** The secret that claimed the room; only this desktop has it. */
  hostSecret: string;
  /** The relay's deployment key (`CLAIM_SECRET`), which a new room is claimed with. */
  claim?: string;
  /** The keys phones may join with now; asked again by `refreshKeys`. */
  keys(): RelayKey[];
  /** The relay took the keys (it knows phones' own), or this connection has not said so. */
  keyed?(keyed: boolean): void;
  crypto: RelayCrypto;
  /** The gateway's loopback port while it listens. */
  port(): number | undefined;
  /** Up or down, as the gateway should take the relay's requests (`PhoneGateway.setRelayActive`). */
  active(active: boolean): void;
  status?(state: RelayTunnelState, detail?: string): void;
  /** A phone turned away for its key, and why, for the desktop to say too. */
  refused?(reason: "old_app" | "shared_key"): void;
  connect?(url: string, protocols: string[]): RelaySocketLike;
  now?(): number;
  /** Tests only: how long the relay has to answer the keys (`KEYS_MS`). */
  keysMs?: number;
  /** Why the relay refused the room's socket, in its words; tests stand in for the relay's own answer. */
  refusal?(url: string, protocols: string[]): Promise<string | undefined>;
}

/**
 * Why a relay refused the desktop's socket: a WebSocket that never opens
 * says only "closed (1006)", so the relay is asked once more as a plain
 * upgrade request and its answer read (a room set up again
 * without the deployment key was refused, and the desktop said nothing of
 * it). Its own words, or none; an upgrade it would grant is let go at once.
 */
export function relayRefusal(url: string, protocols: string[]): Promise<string | undefined> {
  return new Promise((resolve) => {
    let settled = false;
    const done = (value: string | undefined) => { if (!settled) { settled = true; resolve(value); } };
    try {
      const address = new URL(url.replace(/^ws/, "http"));
      const send = address.protocol === "https:" ? secureRequest : request;
      const ask = send(address, { method: "GET", timeout: 5_000, headers: {
        Connection: "Upgrade", Upgrade: "websocket", "Sec-WebSocket-Version": "13",
        "Sec-WebSocket-Key": randomBytes(16).toString("base64"),
        "Sec-WebSocket-Protocol": protocols.join(", "),
      } }, (response) => {
        let body = "";
        response.setEncoding("utf8");
        response.on("data", (chunk: string) => { if (body.length < 512) body += chunk; });
        response.on("end", () => done(response.statusCode && response.statusCode >= 400 ? body.trim().slice(0, 200) : undefined));
        response.on("error", () => done(undefined));
      });
      ask.on("upgrade", (_response, socket) => { socket.destroy(); done(undefined); });
      ask.on("timeout", () => { ask.destroy(); done(undefined); });
      ask.on("error", () => done(undefined));
      ask.end();
    } catch { done(undefined); }
  });
}

/** A refusal the desktop can say in words of its own: the deployment key, or a room that is another desktop's. */
export function refusalDetail(words: string | undefined): string | undefined {
  if (!words) return undefined;
  if (/deployment key/i.test(words)) return "relay_claim_required";
  if (/belongs to another desktop/i.test(words)) return "relay_room_taken";
  return words;
}

/** Only the gateway's API crosses the relay; its pages do not. */
const API = "/phone/api/v1/";
const FORWARDED = ["authorization", "content-type"];
const RETURNED = ["content-type", "retry-after", "cache-control"];
const BACKOFF_MS = [1_000, 2_000, 5_000, 10_000, 30_000];
const KEEPALIVE_MS = 30_000;
/*
 * What a phone may make the desktop hold before the gateway has seen its
 * token (a body was kept whole until its end, whatever its
 * size). A request's body is the gateway's largest read, an authenticated
 * RPC's; a phone's open bodies together, two of those; its streams, a few
 * more than its app keeps open.
 */
const MAX_BODY = RPC_BODY.limit;
const MAX_HELD = 2 * RPC_BODY.limit;
const MAX_STREAMS = 16;
/**
 * The largest frame one sealed record may carry: the relay takes 1 MiB a
 * message (services/relay, MAX_MESSAGE) and closes the desktop's own
 * connection, every phone with it, on a larger one. Sealing
 * adds 37 bytes (a 9-byte head, a 12-byte nonce, a 16-byte tag).
 */
const RELAY_RECORD = 1024 * 1024 - 64;

interface Stream {
  kind: "request" | "socket";
  method?: string;
  path?: string;
  headers?: Record<string, string>;
  body: Uint8Array[];
  /** A request's body bytes so far. */
  bytes: number;
  /** A socket's, once the gateway has opened it; until then the stream stands for it. */
  socket?: LoopbackSocket;
}

/** One phone in the room: the key it came with, its channel once agreed, what it has open, and the order its records are handled in. */
class Phone {
  entry?: Entry;
  /** Its key opens everything: its own, or the room's one key on a relay that knows no other. */
  full = false;
  channel?: SealedChannel;
  readonly streams = new Map<number, Stream>();
  /** Request body bytes held for all its streams. */
  held = 0;
  /** Forgotten: what is still being opened for it is closed once it opens. */
  left = false;
  inbound: Promise<void> = Promise.resolve();
  outbound: Promise<void> = Promise.resolve();
  readonly batcher: Batcher;
  constructor(send: (record: Uint8Array) => void) { this.batcher = new Batcher(send); }
}

/**
 * The desktop's end of the relay: it dials out to the room and holds
 * the connection, answers each phone's hello, opens what the phone seals and
 * carries it to the gateway on loopback as `RELAY_ORIGIN`, and seals the
 * answers back in batches. It sees the phone's requests as the gateway does;
 * the relay sees ciphertext.
 */
export class RelayTunnel {
  private socket?: RelaySocketLike;
  private readonly phones = new Map<number, Phone>();
  /** The keys phones may come with, by their join hash. */
  private entries = new Map<string, Entry>();
  private readonly derived = new Map<string, Promise<{ joinHash: string; tunnelKey: Uint8Array }>>();
  /** What the relay was last told, so the same keys are not sent twice. */
  private told?: string;
  private keyedNow = false;
  /** The relay left the keys unanswered on a connection where it answered none: one from before keys. Kept until it answers. */
  private outdatedNow = false;
  /**
   * The keys messages sent on this connection and those the relay answered.
   * It answers each in turn, so an answer is to the oldest unanswered, and a
   * message waits for its own, not for the first to come back.
   */
  private keysSent = 0;
  private keysAnswered = 0;
  private waiting: Array<{ upTo: number; done(): void }> = [];
  /** The answer to the last keys sent, which the same keys told again wait for as well. */
  private telling: Promise<void> = Promise.resolve();
  /** Key changes one after another, so an older reading never replaces a newer. */
  private changes: Promise<void> = Promise.resolve();
  private stopped = true;
  private attempt = 0;
  private retry?: ReturnType<typeof setTimeout>;
  private keepalive?: ReturnType<typeof setInterval>;

  constructor(private readonly options: RelayTunnelOptions) {}

  async start(): Promise<void> {
    if (!this.stopped) return;
    this.stopped = false;
    await this.queued(() => this.derive());
    this.connect();
  }

  /** Whether the relay on this connection took the keys: it knows phones' own, and pairing codes' keys reach it. */
  get keyed(): boolean { return this.keyedNow; }

  /**
   * Whether the relay is known to be one from before keys: it left them
   * unanswered when last told, and has not answered since. Not known while
   * the first answer is on its way, nor before the relay was ever reached.
   */
  get outdated(): boolean { return this.outdatedNow; }

  /** Once the relay has answered the keys told so far on this connection, or left them unanswered; at once with no connection. */
  settled(): Promise<void> {
    return this.queued(() => this.telling);
  }

  /**
   * The keys changed (a phone paired, fetched its own or was revoked; a code
   * began or ended): the relay is told, and once it has taken them this
   * resolves; a phone whose key is gone is let go here as well.
   */
  refreshKeys(): Promise<void> {
    return this.queued(async () => {
      await this.derive();
      for (const [connection, phone] of [...this.phones]) if (phone.entry && this.entries.get(phone.entry.joinHash) !== phone.entry) this.drop(connection);
      await this.tell();
    });
  }

  private queued(work: () => Promise<void>): Promise<void> {
    const run = this.changes.then(work);
    this.changes = run.catch(() => undefined);
    return run;
  }

  /** Each key's join hash and tunnel key, worked out once. */
  private async derive(): Promise<void> {
    const keys = this.options.keys().map((key) => ({ key, id: base64url(key.secret) }));
    const next = new Map<string, Entry>();
    for (const { key, id } of keys) {
      let derived = this.derived.get(id);
      if (!derived) { derived = roomKeys(this.options.crypto, key.secret).then(({ joinHash, tunnelKey }) => ({ joinHash, tunnelKey })); this.derived.set(id, derived); }
      const { joinHash, tunnelKey } = await derived;
      const kept = this.entries.get(joinHash);
      next.set(joinHash, kept && kept.kind === key.kind && kept.deviceId === key.deviceId ? kept : { kind: key.kind, ...(key.deviceId ? { deviceId: key.deviceId } : {}), joinHash, tunnelKey });
    }
    this.entries = next;
    const used = new Set(keys.map(({ id }) => id));
    for (const id of [...this.derived.keys()]) if (!used.has(id)) this.derived.delete(id);
  }

  /** The keys, in full, to the relay; this resolves once it has answered them, or left them unanswered too long. */
  private tell(): Promise<void> {
    const socket = this.socket;
    if (!socket || socket.readyState !== 1) return Promise.resolve();
    const keys = [...this.entries.values()].map((entry) => ({ h: entry.joinHash, n: PLACES[entry.kind] }));
    const said = JSON.stringify({ t: "keys", keys, legacy: false });
    if (said === this.told) return this.telling;
    try { socket.send(said); } catch { return Promise.resolve(); }
    this.told = said;
    const upTo = ++this.keysSent;
    this.telling = new Promise((resolve) => {
      const wait = { upTo, done: () => { clearTimeout(timer); resolve(); } };
      const timer = setTimeout(() => {
        this.waiting = this.waiting.filter((item) => item !== wait);
        // Unanswered where nothing was: a relay from before keys, which ignores them.
        if (this.socket === socket && !this.keyedNow) this.outdatedNow = true;
        resolve();
      }, this.options.keysMs ?? KEYS_MS);
      this.waiting.push(wait);
    });
    return this.telling;
  }

  private legacy(): Entry | undefined {
    for (const entry of this.entries.values()) if (entry.kind === "legacy") return entry;
    return undefined;
  }

  stop(): void {
    this.stopped = true;
    clearTimeout(this.retry);
    this.down();
    const socket = this.socket;
    this.socket = undefined;
    socket?.close(1000, "stopped");
    this.options.status?.("stopped");
  }

  /** Give the room up: the relay lets its phones go and keeps nothing of it. */
  leave(): void {
    try { if (this.socket?.readyState === 1) this.socket.send(JSON.stringify({ t: "forget" })); } catch { /* closing */ }
    this.stop();
  }

  private connect(): void {
    if (this.stopped) return;
    this.options.status?.("connecting");
    const url = roomAddress(this.options.url, this.options.room, "host");
    // The room's one key for a relay that knows no phone's own; one that does
    // is told every key once the socket is open, and forgets this one.
    const legacy = this.legacy();
    const protocols = [RELAY_PROTOCOL, `auth.${this.options.hostSecret}`, ...(legacy ? [`join.${legacy.joinHash}`] : []),
      ...(this.options.claim ? [`claim.${this.options.claim}`] : [])];
    let socket: RelaySocketLike;
    try { socket = (this.options.connect ?? defaultRelaySocket)(url, protocols); }
    catch (error) { this.schedule(String(error)); return; }
    socket.binaryType = "arraybuffer";
    this.socket = socket;
    let opened = false;
    socket.onopen = () => {
      if (this.socket !== socket) return;
      opened = true;
      this.attempt = 0;
      this.told = undefined;
      this.options.active(true);
      this.options.status?.("connected");
      this.keepalive = setInterval(() => { try { socket.send("ping"); } catch { /* closing */ } }, KEEPALIVE_MS);
      void this.tell();
    };
    socket.onmessage = (event) => { if (this.socket === socket) this.received(event.data); };
    socket.onclose = (event) => {
      if (this.socket !== socket) return;
      this.socket = undefined;
      this.down();
      // 4001: a newer connection of this desktop took the room.
      if (event.code === 4001) { this.options.status?.("offline", "replaced"); return; }
      const said = event.reason || `closed (${event.code})`;
      if (opened || event.reason) { this.schedule(said); return; }
      // Refused before it opened: the relay's own reason, where it gives one.
      void (this.options.refusal ?? relayRefusal)(url, protocols).then((words) => {
        if (this.stopped || this.socket !== undefined) return;
        this.schedule(refusalDetail(words) ?? said);
      }, () => { if (!this.stopped && this.socket === undefined) this.schedule(said); });
    };
    socket.onerror = () => undefined;
  }

  private schedule(detail: string): void {
    if (this.stopped) return;
    this.options.status?.("offline", detail);
    const delay = BACKOFF_MS[Math.min(this.attempt, BACKOFF_MS.length - 1)];
    this.attempt += 1;
    this.retry = setTimeout(() => this.connect(), delay);
  }

  /** The relay is gone: every phone with it, and the gateway stops taking the relay's requests. */
  private down(): void {
    clearInterval(this.keepalive);
    this.keepalive = undefined;
    this.told = undefined;
    this.keysSent = 0;
    this.keysAnswered = 0;
    this.telling = Promise.resolve();
    if (this.keyedNow) { this.keyedNow = false; this.options.keyed?.(false); }
    for (const wait of this.waiting.splice(0)) wait.done();
    for (const connection of [...this.phones.keys()]) this.forget(connection);
    this.options.active(false);
  }

  private received(data: string | ArrayBuffer): void {
    if (typeof data === "string") {
      if (data === "pong") return;
      let said: { t?: unknown; c?: unknown; k?: unknown; ok?: unknown };
      try { said = JSON.parse(data) as typeof said; } catch { return; }
      if (said.t === "keys" && said.ok === true) {
        const answered = ++this.keysAnswered;
        this.outdatedNow = false;
        if (!this.keyedNow) { this.keyedNow = true; this.options.keyed?.(true); }
        this.waiting = this.waiting.filter((wait) => { if (wait.upTo > answered) return true; wait.done(); return false; });
      }
      if (said.t === "open" && typeof said.c === "number") this.opened(said.c, typeof said.k === "string" ? said.k : undefined);
      if (said.t === "close" && typeof said.c === "number") this.forget(said.c);
      return;
    }
    const bytes = new Uint8Array(data);
    if (bytes.length < 5 || bytes[0] !== RELAY_DATA) return;
    const connection = new DataView(bytes.buffer, bytes.byteOffset).getUint32(1);
    const phone = this.phones.get(connection);
    // Only a phone the relay said came in, with a key known here, is heard.
    if (!phone) { this.drop(connection); return; }
    const payload = bytes.slice(5);
    const handled = phone;
    // Records are numbered: each is opened after the one before it.
    handled.inbound = handled.inbound.then(() => this.fromPhone(connection, handled, payload)).catch(() => this.drop(connection));
  }

  /**
   * A phone came in with the key whose hash is `key`. A relay from before
   * keys names none: its phones hold the room's one key, which opens all
   * there, as it did.
   */
  private opened(connection: number, key: string | undefined): void {
    const entry = key === undefined ? this.legacy() : this.entries.get(key);
    if (!entry) { this.drop(connection); return; }
    const phone = this.phone(connection);
    phone.entry = entry;
    phone.full = entry.kind === "device" || key === undefined;
    this.forget(connection);
    this.phones.set(connection, phone);
  }

  private phone(connection: number): Phone {
    const phone: Phone = new Phone((record) => {
      phone.outbound = phone.outbound.then(async () => {
        if (!phone.channel) return;
        this.toRelay(connection, await phone.channel.seal(record));
      }).catch(() => this.drop(connection));
    });
    return phone;
  }

  private toRelay(connection: number, payload: Uint8Array): void {
    const framed = new Uint8Array(5 + payload.length);
    framed[0] = RELAY_DATA;
    new DataView(framed.buffer).setUint32(1, connection);
    framed.set(payload, 5);
    this.socket?.send(framed);
  }

  /** A phone that broke the protocol is let go; it starts again with a new hello. */
  private drop(connection: number): void {
    this.forget(connection);
    try { this.socket?.send(JSON.stringify({ t: "close", c: connection })); } catch { /* closing */ }
  }

  private forget(connection: number): void {
    const phone = this.phones.get(connection);
    if (!phone) return;
    this.phones.delete(connection);
    phone.left = true;
    for (const stream of phone.streams.values()) stream.socket?.close(1001, "The phone left.");
  }

  private async fromPhone(connection: number, phone: Phone, payload: Uint8Array): Promise<void> {
    if (!phone.entry) throw new Error("A phone without a key.");
    if (!phone.channel) {
      // Answered with the key it came with: a phone's own key's channel is
      // its alone, and one key's records open under no other.
      const { welcome, channel } = await desktopWelcome(this.options.crypto, phone.entry.tunnelKey, payload);
      phone.channel = channel;
      this.toRelay(connection, welcome);
      return;
    }
    for (const frame of decodeFrames(await phone.channel.open(payload))) this.frame(phone, frame);
  }

  private send(phone: Phone, frames: Frame[], now = false): void {
    for (const frame of frames) phone.batcher.push(frame);
    if (now) phone.batcher.flush();
  }

  private frame(phone: Phone, frame: Frame): void {
    const stream = phone.streams.get(frame.stream);
    switch (frame.kind) {
      case "request":
        if (stream || phone.streams.size >= MAX_STREAMS) { this.send(phone, [{ kind: "reset", stream: frame.stream, message: stream ? "That stream is in use." : "Too many requests at once." }], true); return; }
        phone.streams.set(frame.stream, { kind: "request", method: frame.method, path: frame.path, headers: frame.headers, body: [], bytes: 0 });
        return;
      case "body":
        // Only a request has a body; what comes for anything else is not kept.
        if (stream?.kind !== "request") return;
        if (stream.bytes + frame.bytes.length > MAX_BODY || phone.held + frame.bytes.length > MAX_HELD) {
          this.release(phone, frame.stream, stream);
          this.send(phone, [{ kind: "reset", stream: frame.stream, message: "The request is too large." }], true);
          return;
        }
        stream.body.push(frame.bytes);
        stream.bytes += frame.bytes.length;
        phone.held += frame.bytes.length;
        return;
      case "end":
        if (stream?.kind === "request") { this.release(phone, frame.stream, stream); void this.forward(phone, frame.stream, stream); }
        return;
      case "socket":
        if (!phone.full) { this.refuse(phone); this.send(phone, [{ kind: "close", stream: frame.stream, code: 1008, reason: refusal(phone) }], true); return; }
        if (stream || phone.streams.size >= MAX_STREAMS) { this.send(phone, [{ kind: "close", stream: frame.stream, code: 1013, reason: "Too many streams at once." }], true); return; }
        void this.openSocket(phone, frame.stream, frame.path, frame.protocols, frame.pieces === true);
        return;
      case "text":
        stream?.socket?.send(frame.text);
        return;
      case "close":
        stream?.socket?.close(frame.code, frame.reason);
        if (stream) this.release(phone, frame.stream, stream);
        return;
      default:
        return;
    }
  }

  /** Said to the desktop as well: the phone's own message reaches only an app too old to translate it. */
  private refuse(phone: Phone): void {
    try { this.options.refused?.(phone.entry?.kind === "pairing" ? "old_app" : "shared_key"); } catch { /* The desktop's notice cannot break the relay. */ }
  }

  /** A stream is done with: its body no longer counts against its phone. */
  private release(phone: Phone, id: number, stream: Stream): void {
    if (phone.streams.get(id) === stream) phone.streams.delete(id);
    phone.held -= stream.bytes;
    stream.bytes = 0;
  }

  private async forward(phone: Phone, id: number, stream: Stream): Promise<void> {
    const port = this.options.port();
    const path = stream.path ?? "";
    if (!port || !path.startsWith(API)) { this.send(phone, [{ kind: "reset", stream: id, message: port ? "Only the phone API crosses the relay." : "The phone gateway is not running." }], true); return; }
    if (!phone.full && phone.entry && phone.entry.kind !== "device" && !OPENS[phone.entry.kind].includes(`${(stream.method ?? "GET").toUpperCase()} ${path}`)) {
      this.refuse(phone);
      this.send(phone, [{ kind: "reset", stream: id, message: refusal(phone) }], true);
      return;
    }
    const headers: Record<string, string> = { Host: `127.0.0.1:${port}`, Origin: RELAY_ORIGIN };
    for (const name of FORWARDED) { const value = stream.headers?.[name]; if (value) headers[name] = value; }
    const body = Buffer.concat(stream.body.map((part) => Buffer.from(part)));
    if (body.length) headers["content-length"] = String(body.length);
    try {
      const answer = await new Promise<{ status: number; headers: Record<string, string>; body: Buffer }>((resolve, reject) => {
        const outgoing = request({ host: "127.0.0.1", port, path, method: stream.method ?? "GET", headers, agent: false }, (response) => {
          const parts: Buffer[] = [];
          response.on("data", (chunk: Buffer) => parts.push(chunk));
          response.on("end", () => resolve({ status: response.statusCode ?? 502, body: Buffer.concat(parts),
            headers: Object.fromEntries(RETURNED.flatMap((name) => { const value = response.headers[name]; return typeof value === "string" ? [[name, value]] : []; })) }));
          response.on("error", reject);
        });
        outgoing.on("error", reject);
        outgoing.end(body.length ? body : undefined);
      });
      this.send(phone, [{ kind: "response", stream: id, status: answer.status, headers: answer.headers }, ...bodyFrames(id, new Uint8Array(answer.body))], true);
    } catch {
      this.send(phone, [{ kind: "reset", stream: id, message: "The phone gateway did not answer." }], true);
    }
  }

  private async openSocket(phone: Phone, id: number, path: string, protocols: string[], pieces: boolean): Promise<void> {
    const port = this.options.port();
    if (!port || path !== `${API}ws`) { this.send(phone, [{ kind: "close", stream: id, code: 4404, reason: "No such socket." }], true); return; }
    // The stream stands for the socket while the gateway opens it, so a close
    // the phone sends meanwhile is not lost (such a socket
    // stayed open, unknown to the phone, and four of them refused its next).
    const opening: Stream = { kind: "socket", body: [], bytes: 0 };
    phone.streams.set(id, opening);
    try {
      const socket = await LoopbackSocket.open(port, path, protocols, RELAY_ORIGIN);
      if (phone.left || phone.streams.get(id) !== opening) { socket.close(1001, "The phone left."); return; }
      opening.socket = socket;
      // Open first: the gateway's greeting, kept until now, follows it.
      this.send(phone, [{ kind: "socketOpen", stream: id, protocol: socket.protocol }]);
      socket.onText = (text) => {
        // A message longer than the relay takes goes in pieces the phone
        // puts back together; to a phone that cannot, it ends
        // this socket alone, as a WebSocket ends on a message too big for it
        // (1009), not every phone's connection with the desktop's own.
        const frames = textFrames(id, text, RELAY_RECORD);
        if (frames.length > 1 && !pieces) { socket.close(1009, "The message is too large for the relay."); return; }
        this.send(phone, frames);
      };
      socket.onClose = (code, reason) => { if (phone.streams.get(id) === opening) phone.streams.delete(id); this.send(phone, [{ kind: "close", stream: id, code, reason }], true); };
      phone.batcher.flush();
    } catch (error) {
      if (phone.left || phone.streams.get(id) !== opening) return;
      phone.streams.delete(id);
      // As a refused upgrade reads to a phone on the network: the connection
      // failed (1006), and the phone asks for a new ticket, which says
      // whether it is still paired. Not 4401, which would end it as revoked.
      this.send(phone, [{ kind: "close", stream: id, code: 1006, reason: error instanceof Error ? error.message : "refused" }], true);
    }
  }
}

/**
 * Why a key that is not the phone's own was refused: what the phone should
 * do. A pairing code's key used past pairing is held only by an app from
 * before phones fetched their own (the
 * person's phone): updating the app and pairing again is the way out.
 */
export const OLD_PHONE_APP = "Synchord on this phone is too old: update the app, then pair it again.";
function refusal(phone: Phone): string {
  return phone.entry?.kind === "pairing"
    ? OLD_PHONE_APP
    : "Update Synchord on this phone: it still holds the relay key from before each phone had its own.";
}
