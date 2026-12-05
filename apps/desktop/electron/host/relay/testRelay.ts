import { createHash } from "node:crypto";

import type { RelaySocketLike } from "../../../../../packages/phone-client/relay/room";

/**
 * Stand-ins for the relay's room in tests (services/relay is tested on its
 * own): the desktop's socket to it, and phones' sockets that it routes, with
 * deliveries later and in order, as a network's are. As the relay does, it
 * lets in a phone whose key the desktop named (`keys`), or the room's one
 * token's (`join.`), says which key a phone came with, and closes the phones
 * of a key withdrawn; `old` is a relay from before keys, which knows the one
 * token alone.
 */
const hash = (text: string) => createHash("sha256").update(text).digest("base64url");

/** The relay's room as the tunnel sees it: what the tunnel sends, and what a phone sends it. */
export class StandInRelay implements RelaySocketLike {
  binaryType = "blob"; readyState = 0;
  readonly sent: (string | Uint8Array)[] = [];
  readonly phones = new Map<number, StandInPhone>();
  /** The keys the desktop named, by hash, with their places. */
  readonly keys = new Map<string, number>();
  /** The hash of the room's one token, from the desktop's `join.`. */
  legacy?: string;
  /** Its answers to the keys wait for `answerKeys`, as a slow relay's would. */
  holdKeys: boolean;
  private readonly heldKeys: Array<() => void> = [];
  private nextPhone = 100;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string | ArrayBuffer }) => void) | null = null;
  onclose: ((event: { code: number; reason: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(readonly url: string, readonly protocols: string[], readonly old = false, hold = false) {
    this.legacy = protocols.find((item) => item.startsWith("join."))?.slice(5);
    this.holdKeys = hold;
  }
  send(data: string | Uint8Array): void {
    const item = typeof data === "string" ? data : new Uint8Array(data);
    this.sent.push(item);
    // What is for a phone that joined, it is given, as the room does.
    if (typeof item === "string") {
      if (!item.startsWith("{")) return;
      const said = JSON.parse(item) as { t?: string; c?: number; keys?: Array<{ h: string; n: number }>; legacy?: boolean };
      if (said.t === "close") this.phones.get(said.c ?? -1)?.drop(4003, "closed by the desktop");
      if (said.t === "keys" && !this.old) {
        const take = () => {
          this.keys.clear();
          for (const key of said.keys ?? []) this.keys.set(key.h, key.n);
          if (said.legacy === false) this.legacy = undefined;
          for (const phone of [...this.phones.values()]) {
            if (this.admits(phone.key)) continue;
            phone.drop(4005, "key withdrawn");
            this.text(JSON.stringify({ t: "close", c: phone.connection }));
          }
          this.text(JSON.stringify({ t: "keys", ok: true }));
        };
        if (this.holdKeys) this.heldKeys.push(take); else setTimeout(take, 0);
      }
      return;
    }
    if (item[0] === 1) this.phones.get(new DataView(item.buffer, item.byteOffset).getUint32(1))?.deliver(item.slice(5));
  }
  admits(key: string): boolean { return this.keys.has(key) || this.legacy === key; }
  /** Takes and answers the keys held so far, the oldest first, `count` of them. */
  answerKeys(count = Infinity): void { for (const take of this.heldKeys.splice(0, count)) take(); }
  /** The keys messages the desktop sent. */
  keysTold(): number { return this.sent.filter((item) => typeof item === "string" && item.startsWith("{\"t\":\"keys\"")).length; }
  private announce(phone: StandInPhone): void {
    this.text(JSON.stringify(this.old ? { t: "open", c: phone.connection } : { t: "open", c: phone.connection, k: phone.key }));
  }
  /** A phone joins: refused as an upgrade is when its key is not the room's; else it hears whether the desktop is there, and the desktop hears of it. */
  join(url: string, protocols: string[]): StandInPhone {
    const key = hash(protocols.find((item) => item.startsWith("auth."))?.slice(5) ?? "");
    const phone = new StandInPhone(url, protocols, this, this.nextPhone++, key);
    if (!this.admits(key)) { setTimeout(() => phone.refused(), 0); return phone; }
    this.phones.set(phone.connection, phone);
    setTimeout(() => {
      const online = this.readyState === 1;
      phone.readyState = 1; phone.onopen?.();
      phone.onmessage?.({ data: JSON.stringify({ t: "host", online }) });
      if (online) this.announce(phone);
    }, 0);
    return phone;
  }
  close(code = 1000, reason = ""): void { this.readyState = 3; this.onclose?.({ code, reason }); }
  /** The desktop's socket opens: it hears of the phones already waiting, and they of it. */
  open(): void {
    this.readyState = 1; this.onopen?.();
    for (const phone of this.phones.values()) {
      if (phone.readyState !== 1) continue;
      this.announce(phone);
      phone.onmessage?.({ data: JSON.stringify({ t: "host", online: true }) });
    }
  }
  text(text: string): void { this.onmessage?.({ data: text }); }
  binary(connection: number, payload: Uint8Array): void {
    const framed = new Uint8Array(5 + payload.length);
    framed[0] = 1; new DataView(framed.buffer).setUint32(1, connection); framed.set(payload, 5);
    this.onmessage?.({ data: framed.buffer });
  }
  /** The tunnel's binary messages to one phone, with their routing header taken off. */
  toPhone(connection: number): Uint8Array[] {
    return this.sent.filter((item): item is Uint8Array => typeof item !== "string" && item[0] === 1 && new DataView(item.buffer, item.byteOffset).getUint32(1) === connection).map((item) => item.slice(5));
  }
  /** The last keys the desktop named, as hashes with their places. */
  named(): Array<{ h: string; n: number }> | undefined {
    for (let index = this.sent.length - 1; index >= 0; index -= 1) {
      const item = this.sent[index];
      if (typeof item === "string" && item.startsWith("{\"t\":\"keys\"")) return (JSON.parse(item) as { keys: Array<{ h: string; n: number }> }).keys;
    }
    return undefined;
  }
}

/** A phone's socket to the stand-in room, delivering as a network does: later, and in order. */
export class StandInPhone implements RelaySocketLike {
  binaryType = "blob"; readyState = 0;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string | ArrayBuffer }) => void) | null = null;
  onclose: ((event: { code: number; reason: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(readonly url: string, readonly protocols: string[], private readonly room: StandInRelay, readonly connection: number, readonly key = "") {}
  send(data: string | Uint8Array): void {
    if (this.readyState !== 1) throw new Error("not open");
    if (typeof data === "string") { if (data === "ping") setTimeout(() => this.onmessage?.({ data: "pong" }), 0); return; }
    const copy = new Uint8Array(data);
    setTimeout(() => { if (this.readyState === 1) this.room.binary(this.connection, copy); }, 0);
  }
  close(code = 1000, reason = ""): void {
    if (this.readyState === 3) return;
    this.readyState = 3;
    this.room.phones.delete(this.connection);
    this.room.text(JSON.stringify({ t: "close", c: this.connection }));
    setTimeout(() => this.onclose?.({ code, reason }), 0);
  }
  deliver(payload: Uint8Array): void { setTimeout(() => { if (this.readyState === 1) this.onmessage?.({ data: payload.slice().buffer }); }, 0); }
  drop(code: number, reason: string): void {
    if (this.readyState === 3) return;
    this.readyState = 3;
    this.room.phones.delete(this.connection);
    setTimeout(() => this.onclose?.({ code, reason }), 0);
  }
  /** Refused at the upgrade, as a WebSocket reads a 403: closed, with nothing said. */
  refused(): void { this.readyState = 3; this.onclose?.({ code: 1006, reason: "" }); }
}

export async function until<T>(read: () => T | undefined, ms = 5000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) { const value = read(); if (value !== undefined) return value; if (Date.now() > end) throw new Error("nothing came"); await new Promise((resolve) => setTimeout(resolve, 15)); }
}
