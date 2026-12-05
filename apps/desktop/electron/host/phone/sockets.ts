import { createHash, randomBytes } from "node:crypto";
import type { IncomingMessage } from "node:http";
import type { Duplex } from "node:stream";
import type { PhoneBootstrap, PhoneRpcRequest, PhoneSocketTicket } from "../../../src/phoneContract";
import type { PhoneAuthorization } from "./auth";
import type { StoredPhoneDevice } from "./store";
import { RELAY_ORIGIN } from "./http";
import { PhoneError } from "./policy";
import { PhoneReadModel, type PhoneNotification } from "./readModel";
import { identifier, params, REPLY_LIMIT, PhoneRpcFailure, rpcError, rpcRequest, rpcResult } from "./rpc";
import { PhoneWebSocket, websocketHandshake } from "./websocket";

const digest = (ticket: string) => createHash("sha256").update(ticket).digest("hex");
interface Client {
  /** `origin`: RELAY_ORIGIN for a socket the relay tunnel carries, the public origin otherwise. */
  peer: PhoneWebSocket; deviceId: string; origin: string; watches: Set<string>; epoch: number;
  pendingWatch?: { ids: Set<string>; events: PhoneNotification[]; bytes: number };
  requests: number; queue: Promise<void>;
}
interface Options {
  authorization: PhoneAuthorization; model: PhoneReadModel; now?: () => number;
  active(): boolean; origin(): string | null; bootstrap(device: StoredPhoneDevice): PhoneBootstrap;
  /** Whether the relay tunnel runs, and whether a request is one it carries (server.ts). */
  relayActive?(): boolean; relayRequest?(request: IncomingMessage): boolean;
}
/** Tickets and sockets are ephemeral and bound to this listener/boot. */
export class PhoneSockets {
  private readonly tickets = new Map<string, { deviceId: string; origin: string; expires: number }>();
  private readonly clients = new Set<Client>();
  private readonly unsubscribe: () => void;
  private readonly now: () => number;
  constructor(private readonly options: Options) {
    this.now = options.now ?? Date.now;
    this.unsubscribe = options.model.subscribe((event) => this.notification(event));
  }
  /** A one-use ticket for the way it was asked for: `origin` is RELAY_ORIGIN through the relay, the public origin otherwise. */
  ticket(device: StoredPhoneDevice, requested?: string): PhoneSocketTicket {
    const origin = requested === RELAY_ORIGIN && this.options.relayActive?.() ? RELAY_ORIGIN : this.options.origin();
    if (!origin || !this.options.active()) throw new PhoneError(503, "service_unavailable", "The phone gateway is not running.");
    for (const [key, ticket] of this.tickets) if (ticket.expires <= this.now()) this.tickets.delete(key);
    if ([...this.tickets.values()].filter((ticket) => ticket.deviceId === device.id).length >= 8) {
      throw new PhoneError(429, "rate_limited", "Too many unused WebSocket tickets. Retry in 30 seconds.", 30);
    }
    const ticket = randomBytes(32).toString("base64url"), expiresAtUnixMs = this.now() + 30_000;
    this.tickets.set(digest(ticket), { deviceId: device.id, origin, expires: expiresAtUnixMs });
    return { ticket, expiresAtUnixMs, protocol: "synchord.phone.v1" };
  }
  upgrade(request: IncomingMessage, socket: Duplex, head: Buffer): void {
    const handshake = websocketHandshake(request);
    const key = digest(handshake.ticket), ticket = this.tickets.get(key);
    // The socket is opened the way its ticket was asked for, and that way is still open.
    const expected = this.options.relayRequest?.(request) ? RELAY_ORIGIN : this.options.origin();
    if (!ticket || ticket.expires <= this.now() || !expected || ticket.origin !== expected) {
      this.tickets.delete(key); throw new PhoneError(401, "unauthorized", "The WebSocket ticket is invalid or expired.");
    }
    const device = this.options.authorization.device(ticket.deviceId);
    if ([...this.clients].filter((client) => client.deviceId === device.id).length >= 4) {
      throw new PhoneError(429, "rate_limited", "This device already has four phone sockets.", 1);
    }
    this.tickets.delete(key); // No await between checking, consuming and admission.
    socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${handshake.accept}\r\nSec-WebSocket-Protocol: synchord.phone.v1\r\n\r\n`);
    const client: Client = {
      deviceId: device.id, origin: expected, watches: new Set(), epoch: 0, requests: 0, queue: Promise.resolve(),
      peer: new PhoneWebSocket(socket, (text) => this.message(client, text), () => this.clients.delete(client)),
    };
    this.clients.add(client);
    const { protocolVersion, serverId, bootId } = this.options.bootstrap(device);
    client.peer.send({ jsonrpc: "2.0", method: "phone.hello", params: { protocolVersion, serverId, bootId } });
    client.peer.send({ jsonrpc: "2.0", method: "phone.state", params: this.options.model.state() });
    if (head.length) client.peer.feed(head);
  }
  revoke(deviceId: string): void {
    for (const [key, ticket] of this.tickets) if (ticket.deviceId === deviceId) this.tickets.delete(key);
    for (const client of this.clients) if (client.deviceId === deviceId) client.peer.close(4403, "Device revoked.");
  }
  reset(): void { this.tickets.clear(); for (const client of this.clients) client.peer.close(4403, "Phone origin changed."); }
  /** The relay tunnel is down: what it carried ends, as a socket that may come back does (1001); a phone at the public origin keeps its own. */
  relayDown(): void {
    for (const [key, ticket] of this.tickets) if (ticket.origin === RELAY_ORIGIN) this.tickets.delete(key);
    for (const client of this.clients) if (client.origin === RELAY_ORIGIN) client.peer.close(1001, "Phone relay disconnected.");
  }
  close(): void {
    this.tickets.clear(); this.unsubscribe();
    for (const client of this.clients) client.peer.close(1001, "Phone gateway stopping.");
  }
  private authorized(client: Client): boolean {
    try {
      if (!this.options.active()) { client.peer.close(1001, "Phone gateway stopping."); return false; }
      this.options.authorization.device(client.deviceId); return client.peer.open;
    } catch { client.peer.close(4403, "Device authorization unavailable."); return false; }
  }
  private message(client: Client, text: string): void {
    if (!this.authorized(client)) return;
    let request: PhoneRpcRequest;
    try { request = rpcRequest(JSON.parse(text)); }
    catch { client.peer.close(1008, "Invalid phone JSON-RPC request."); return; }
    if (client.requests >= 8) {
      client.peer.send(rpcError(request.id, new PhoneRpcFailure(-32041, "Too many pending socket requests."))); return;
    }
    client.requests++;
    const queuedEpoch = client.epoch;
    client.queue = client.queue.then(async () => {
      if (!this.authorized(client)) return;
      try {
        if (queuedEpoch !== client.epoch) throw new PhoneRpcFailure(-32041, "Service connection changed. Send a fresh request.");
        if (request.method === "phone.ping") {
          const p = params(request.params, ["nonce"]);
          if (typeof p.nonce !== "string" || [...p.nonce].length > 128) throw new PhoneRpcFailure(-32602, "Invalid nonce.");
          client.peer.send(rpcResult(request.id, { pong: p.nonce }));
        } else if (request.method === "phone.unwatch") {
          const ids = this.ids(request.params);
          for (const id of ids) client.watches.delete(id);
          client.peer.send(rpcResult(request.id, { sessionIds: [...client.watches] }));
        } else if (request.method === "phone.watch") {
          const ids = this.ids(request.params);
          if (new Set([...client.watches, ...ids]).size > 8) throw new PhoneRpcFailure(-32602, "At most eight sessions may be watched.");
          const epoch = client.epoch;
          // The global observer is already attached. Buffer new watches before
          // any head read; old watches continue their existing event stream.
          const pending = { ids: new Set(ids.filter((id) => !client.watches.has(id))), events: [] as PhoneNotification[], bytes: 0 };
          client.pendingWatch = pending;
          const heads: Record<string, number> = Object.create(null) as Record<string, number>;
          for (const id of ids) heads[id] = await this.options.model.head(id);
          if (epoch !== client.epoch) throw new PhoneRpcFailure(-32041, "Service connection changed. Watch again.");
          if (!this.authorized(client)) return;
          for (const id of ids) client.watches.add(id);
          client.pendingWatch = undefined;
          client.peer.send(rpcResult(request.id, { sessionIds: [...client.watches], heads }));
          for (const event of pending.events) client.peer.send({ jsonrpc: "2.0", ...event });
        } else throw new PhoneRpcFailure(-32601, "Method is not available on the phone socket.");
      } catch (error) {
        client.pendingWatch = undefined;
        const failure = error instanceof PhoneError ? new PhoneRpcFailure(-32041, error.message) : error;
        if (this.authorized(client)) client.peer.send(rpcError(request.id, failure));
      }
    }).finally(() => { client.requests--; });
  }
  private ids(value: unknown): string[] {
    const p = params(value, ["sessionIds"]);
    if (!Array.isArray(p.sessionIds) || p.sessionIds.length > 8 || p.sessionIds.some((id) => !identifier(id))
      || new Set(p.sessionIds).size !== p.sessionIds.length) throw new PhoneRpcFailure(-32602, "Use at most eight distinct sessionIds.");
    return p.sessionIds as string[];
  }
  private notification(event: PhoneNotification): void {
    for (const client of this.clients) {
      if (!this.authorized(client)) continue;
      if (event.method === "phone.connection") {
        client.epoch++; client.watches.clear(); client.pendingWatch = undefined; continue;
      }
      if (event.method === "session.event") {
        const id = (event.params as { event: { sessionId: string } }).event.sessionId;
        if (client.watches.has(id)) client.peer.send({ jsonrpc: "2.0", ...event });
        else if (client.pendingWatch?.ids.has(id)) {
          const pending = client.pendingWatch;
          pending.bytes += Buffer.byteLength(JSON.stringify(event));
          if (pending.bytes + client.peer.bufferedBytes > REPLY_LIMIT) client.peer.close(1013, "Slow client. Resynchronize history.");
          else pending.events.push(event);
        }
      } else client.peer.send({ jsonrpc: "2.0", ...event });
    }
  }
}
