/**
 * Synchord's phone relay: a meeting point on the person's own
 * Cloudflare account, so that a phone reaches the desktop without Tailscale.
 * The desktop dials out and holds one socket to its room; a phone dials the
 * same room; the room passes each side's messages to the other and nothing
 * else. What they say to each other is sealed between them with a key from
 * the pairing QR, which the relay never sees: it reads the first five bytes
 * of a message the desktop sends (which phone it is for) and no more.
 *
 * A room belongs to the first desktop that claims it, by a secret only that
 * desktop holds; with a deployment key set (`CLAIM_SECRET`), only a desktop
 * that shows it claims a new room. A phone joins with a key the
 * desktop named to the room: its own, given when it paired, or a pairing
 * code's while the code lasts; each key has its own number of places, and a
 * key the desktop withdraws closes the phones that joined with it. A desktop from before keys names one token for every phone instead.
 * All of these travel in the WebSocket's subprotocols, which no address or log
 * line carries, and are kept here as hashes.
 */

export interface Env {
  ROOMS: DurableObjectNamespace;
  /** `wrangler secret put CLAIM_SECRET`: what a desktop shows to claim a new room. Unset, any desktop may. */
  CLAIM_SECRET?: string;
}

/**
 * The subprotocol both sides speak; the others they offer carry their proof.
 * Not exported: a Worker's module exports only its handlers and classes.
 */
const PROTOCOL = "synchord-relay.v1";
/** A room's name, a token and a hash, as they travel: URL-safe base64, no padding. */
const NAME = /^[A-Za-z0-9_-]{22,64}$/;
const TOKEN = /^[A-Za-z0-9_-]{32,128}$/;
const HASH = /^[A-Za-z0-9_-]{43}$/;
/** Phones in a room at once; a personal relay needs a few, a stranger gets none. */
const MAX_PHONES = 16;
/** Phones under the one token of a desktop from before keys, as then. */
const LEGACY_PHONES = 8;
/** Keys a desktop names at once, and the places one key may hold. */
const MAX_KEYS = 24;
const MAX_PLACES = 8;
/** The largest message passed on; the two ends cut what is longer into pieces. */
const MAX_MESSAGE = 1024 * 1024;
/** Kinds of binary message between the desktop and the room. */
const DATA = 1;

/**
 * What a socket is, kept with it across the room's sleep: a phone's number and
 * the hash of the key it joined with. A phone the room itself let go is
 * marked, so the desktop is told once.
 */
type Attachment = { role: "host" } | { role: "phone"; connection: number; key: string; dropped?: true };
/** `WebSocket.OPEN`: a socket being closed, by either side, is no longer this. */
const OPEN = 1;

const text = (status: number, body: string) =>
  new Response(body, { status, headers: { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "no-store" } });

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname === "/") return text(200, "Synchord relay\n");
    const match = /^\/v1\/rooms\/([^/]+)\/(host|phone)$/.exec(url.pathname);
    if (!match || !NAME.test(match[1])) return text(404, "Not found\n");
    if (request.method !== "GET" || request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return text(426, "Expected a WebSocket\n");
    }
    return env.ROOMS.get(env.ROOMS.idFromName(match[1])).fetch(request);
  },
} satisfies ExportedHandler<Env>;

async function sha256(value: string): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value)));
  let binary = "";
  for (const byte of digest) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/** Equal without telling, by time, where two strings first differ. */
function same(left: string, right: string): boolean {
  if (left.length !== right.length) return false;
  let difference = 0;
  for (let index = 0; index < left.length; index += 1) difference |= left.charCodeAt(index) ^ right.charCodeAt(index);
  return difference === 0;
}

/** What a caller offered beside the protocol's name: `auth.<token>` and, from a desktop, `join.<hash>` and `claim.<key>`. */
function offered(request: Request): { speaks: boolean; auth?: string; join?: string; claim?: string } {
  const protocols = (request.headers.get("Sec-WebSocket-Protocol") ?? "").split(",").map((item) => item.trim());
  const value = (prefix: string) => protocols.find((item) => item.startsWith(prefix))?.slice(prefix.length);
  return { speaks: protocols.includes(PROTOCOL), auth: value("auth."), join: value("join."), claim: value("claim.") };
}

/** The keys a desktop names, by their hashes, with the places each may hold. */
type Keys = Record<string, number>;

export class Room implements DurableObject {
  constructor(private readonly ctx: DurableObjectState, private readonly env: Env) {
    // Either side keeps its socket alive with the word "ping", answered
    // without waking the room.
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  async fetch(request: Request): Promise<Response> {
    const role = new URL(request.url).pathname.endsWith("/host") ? "host" : "phone";
    const proof = offered(request);
    if (!proof.speaks || !proof.auth || !TOKEN.test(proof.auth)) return text(400, "Bad request\n");
    const given = await sha256(proof.auth);
    const owner = await this.ctx.storage.get<string>("hostHash");
    if (role === "host") {
      if (owner !== undefined && !same(owner, given)) return text(403, "This room belongs to another desktop\n");
      if (proof.join !== undefined && !HASH.test(proof.join)) return text(400, "Bad request\n");
      if (owner === undefined) {
        const deployment = this.env.CLAIM_SECRET;
        if (deployment && (!proof.claim || !same(await sha256(proof.claim), await sha256(deployment)))) {
          return text(403, "This relay asks for its deployment key to set up a room\n");
        }
        await this.ctx.storage.put("hostHash", given);
      }
      if (proof.join !== undefined) await this.ctx.storage.put("joinHash", proof.join);
    } else {
      const keys = (await this.ctx.storage.get<Keys>("keys")) ?? {};
      const join = await this.ctx.storage.get<string>("joinHash");
      const places = Object.hasOwn(keys, given) ? keys[given] : join !== undefined && same(join, given) ? LEGACY_PHONES : undefined;
      // A room nobody claimed and a key it does not know read alike to a stranger.
      if (places === undefined) return text(403, "Not allowed\n");
      const phones = this.phones();
      if (phones.length >= MAX_PHONES || phones.filter((phone) => (phone.deserializeAttachment() as Attachment & { key?: string }).key === given).length >= places) {
        return text(429, "Too many phones in this room\n");
      }
    }

    const pair = new WebSocketPair();
    const [client, server] = [pair[0], pair[1]];
    if (role === "host") {
      // One desktop holds the room; a newer socket of the same desktop takes over.
      for (const old of this.hosts()) old.close(4001, "replaced");
      this.ctx.acceptWebSocket(server, ["host"]);
      server.serializeAttachment({ role: "host" } satisfies Attachment);
      for (const phone of this.phones()) {
        const attachment = phone.deserializeAttachment() as Attachment;
        if (attachment.role !== "phone") continue;
        server.send(JSON.stringify({ t: "open", c: attachment.connection, k: attachment.key }));
        phone.send(JSON.stringify({ t: "host", online: true }));
      }
    } else {
      const connection = ((await this.ctx.storage.get<number>("next")) ?? 0) + 1;
      await this.ctx.storage.put("next", connection >= 0xffff_fff0 ? 0 : connection);
      this.ctx.acceptWebSocket(server, ["phone", `phone:${connection}`]);
      server.serializeAttachment({ role: "phone", connection, key: given } satisfies Attachment);
      const host = this.host();
      server.send(JSON.stringify({ t: "host", online: host !== undefined }));
      // Which key it came with, so the desktop answers it with that key's own.
      host?.send(JSON.stringify({ t: "open", c: connection, k: given }));
    }
    return new Response(null, { status: 101, webSocket: client, headers: { "Sec-WebSocket-Protocol": PROTOCOL } });
  }

  /** The sockets still open; the room's list also holds those on their way out. */
  private hosts(): WebSocket[] {
    return this.ctx.getWebSockets("host").filter((socket) => socket.readyState === OPEN);
  }
  private host(): WebSocket | undefined {
    return this.hosts().at(-1);
  }
  private phones(): WebSocket[] {
    return this.ctx.getWebSockets("phone").filter((socket) => socket.readyState === OPEN);
  }
  /** The room lets a phone go and tells the desktop, which hears of it here and not again when the socket closes. */
  private drop(phone: WebSocket, code: number, reason: string): void {
    const attachment = phone.deserializeAttachment() as Attachment;
    if (attachment.role !== "phone") return;
    phone.serializeAttachment({ ...attachment, dropped: true } satisfies Attachment);
    phone.close(code, reason);
    this.host()?.send(JSON.stringify({ t: "close", c: attachment.connection }));
  }

  async webSocketMessage(socket: WebSocket, message: string | ArrayBuffer): Promise<void> {
    const from = socket.deserializeAttachment() as Attachment;
    if (from.role === "phone") {
      // A phone says nothing to the room itself: every message is the desktop's.
      if (typeof message === "string") { this.drop(socket, 4002, "binary only"); return; }
      if (message.byteLength > MAX_MESSAGE) { this.drop(socket, 1009, "too large"); return; }
      const host = this.host();
      if (!host) { socket.send(JSON.stringify({ t: "host", online: false })); return; }
      const framed = new Uint8Array(5 + message.byteLength);
      framed[0] = DATA;
      new DataView(framed.buffer).setUint32(1, from.connection);
      framed.set(new Uint8Array(message), 5);
      host.send(framed);
      return;
    }
    if (typeof message === "string") { await this.control(socket, message); return; }
    if (message.byteLength < 5 || message.byteLength > MAX_MESSAGE + 5) { socket.close(1009, "bad frame"); return; }
    const view = new DataView(message);
    if (view.getUint8(0) !== DATA) return;
    const connection = view.getUint32(1);
    const phone = this.ctx.getWebSockets(`phone:${connection}`).find((candidate) => candidate.readyState === OPEN);
    // A phone that has gone is told to the desktop once more; the message is dropped.
    if (!phone) { socket.send(JSON.stringify({ t: "close", c: connection })); return; }
    phone.send(message.slice(5));
  }

  /** What the desktop says to the room: drop a phone, name the keys phones join with, or give the room up. */
  private async control(socket: WebSocket, message: string): Promise<void> {
    let said: { t?: unknown; c?: unknown; keys?: unknown; legacy?: unknown };
    try { said = JSON.parse(message) as typeof said; } catch { socket.close(4002, "bad control"); return; }
    if (said.t === "keys") {
      // The keys in full each time: a key left out is withdrawn, and the
      // phones that joined with it are closed (4005). `legacy: false` gives
      // up the one token of the room's first desktop for good.
      const named = Array.isArray(said.keys) ? said.keys : undefined;
      const keys: Keys = {};
      if (!named || named.length > MAX_KEYS || !named.every((item: { h?: unknown; n?: unknown }) => item && typeof item.h === "string" && HASH.test(item.h)
        && typeof item.n === "number" && Number.isInteger(item.n) && item.n >= 1 && item.n <= MAX_PLACES)) { socket.close(4002, "bad control"); return; }
      for (const item of named as { h: string; n: number }[]) keys[item.h] = item.n;
      await this.ctx.storage.put("keys", keys);
      if (said.legacy === false) await this.ctx.storage.delete("joinHash");
      const join = await this.ctx.storage.get<string>("joinHash");
      for (const phone of this.phones()) {
        const attachment = phone.deserializeAttachment() as Attachment;
        if (attachment.role !== "phone" || Object.hasOwn(keys, attachment.key) || (join !== undefined && same(join, attachment.key ?? ""))) continue;
        this.drop(phone, 4005, "key withdrawn");
      }
      socket.send(JSON.stringify({ t: "keys", ok: true }));
    } else if (said.t === "close" && typeof said.c === "number") {
      for (const phone of this.ctx.getWebSockets(`phone:${said.c}`)) if (phone.readyState === OPEN) this.drop(phone, 4003, "closed by the desktop");
    } else if (said.t === "forget") {
      // The desktop leaves the relay: its phones are let go and nothing of the room is kept.
      for (const phone of this.phones()) {
        phone.serializeAttachment({ ...(phone.deserializeAttachment() as Attachment), dropped: true } as Attachment);
        phone.close(4004, "room closed");
      }
      await this.ctx.storage.deleteAll();
      socket.close(1000, "forgotten");
    }
  }

  async webSocketClose(socket: WebSocket, code: number): Promise<void> {
    const from = socket.deserializeAttachment() as Attachment | null;
    try { socket.close(code === 1005 || code === 1006 ? 1000 : code, "closed"); } catch { /* already closed */ }
    if (!from) return;
    if (from.role === "phone") {
      if (!from.dropped) this.host()?.send(JSON.stringify({ t: "close", c: from.connection }));
      return;
    }
    // The desktop went away, unless a newer socket of it holds the room; its
    // phones wait and are told when it is back.
    if (this.hosts().length > 0) return;
    for (const phone of this.phones()) phone.send(JSON.stringify({ t: "host", online: false }));
  }

  async webSocketError(socket: WebSocket): Promise<void> {
    await this.webSocketClose(socket, 1011);
  }
}
