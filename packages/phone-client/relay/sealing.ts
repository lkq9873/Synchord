/**
 * The sealed channel between a phone and its desktop through the relay
 * (services/relay). The relay passes bytes it cannot read: both ends
 * hold a secret from the pairing QR and derive from it the room's join token
 * (which the relay checks by hash) and the tunnel key (which never leaves the
 * two ends). Each connection then agrees fresh keys from a nonce of each side,
 * so a record from one connection opens in no other, and numbers its records,
 * so none can be dropped, repeated or reordered unnoticed.
 *
 * The cryptography is the platform's, given as `RelayCrypto`: WebCrypto on
 * the desktop and in tests, expo-crypto in the Android app. HMAC and HKDF are
 * built here on SHA-256 alone, the one primitive both offer alike.
 */

/** What each end supplies. `seal` returns nonce (12) ‖ ciphertext ‖ tag (16), AES-256-GCM. */
export interface RelayCrypto {
  random(length: number): Uint8Array;
  sha256(data: Uint8Array): Promise<Uint8Array>;
  seal(key: Uint8Array, plain: Uint8Array, aad: Uint8Array): Promise<Uint8Array>;
  /** Throws when the record does not open under the key and these associated bytes. */
  open(key: Uint8Array, sealed: Uint8Array, aad: Uint8Array): Promise<Uint8Array>;
}

export const VERSION = 1;
const HELLO = 1;
const WELCOME = 2;
const RECORD = 3;
const NONCE = 16;
const BLOCK = 64;
const text = new TextEncoder();

export class RelaySealError extends Error {
  constructor(message: string) { super(message); this.name = "RelaySealError"; }
}

const concat = (...parts: Uint8Array[]) => {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of parts) { out.set(part, at); at += part.length; }
  return out;
};

/** HMAC-SHA-256 (RFC 2104). */
export async function hmac(crypto: RelayCrypto, key: Uint8Array, data: Uint8Array): Promise<Uint8Array> {
  let block = key.length > BLOCK ? await crypto.sha256(key) : key;
  block = concat(block, new Uint8Array(BLOCK - block.length));
  const pad = (byte: number) => block.map((value) => value ^ byte);
  return crypto.sha256(concat(pad(0x5c), await crypto.sha256(concat(pad(0x36), data))));
}

/** HKDF-SHA-256 (RFC 5869). */
export async function hkdf(crypto: RelayCrypto, secret: Uint8Array, salt: Uint8Array, info: Uint8Array, length: number): Promise<Uint8Array> {
  if (length > 255 * 32) throw new RelaySealError("HKDF output too long");
  const key = await hmac(crypto, salt.length ? salt : new Uint8Array(32), secret);
  const out: Uint8Array[] = [];
  let previous: Uint8Array = new Uint8Array(0);
  for (let counter = 1; out.length * 32 < length; counter += 1) {
    previous = await hmac(crypto, key, concat(previous, info, new Uint8Array([counter])));
    out.push(previous);
  }
  return concat(...out).slice(0, length);
}

export const base64url = (bytes: Uint8Array) => {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

const SALT = text.encode("synchord-relay-v1");

/**
 * What a pairing secret gives: the token a phone shows the relay to join the
 * room, and the key the two ends seal with. The desktop tells the relay only
 * the token's hash (`join.<hash>`).
 */
export async function roomKeys(crypto: RelayCrypto, secret: Uint8Array): Promise<{ joinToken: string; joinHash: string; tunnelKey: Uint8Array }> {
  if (secret.length < 32) throw new RelaySealError("A pairing secret has at least 32 bytes");
  const joinToken = base64url(await hkdf(crypto, secret, SALT, text.encode("join"), 32));
  return { joinToken, joinHash: base64url(await crypto.sha256(text.encode(joinToken))), tunnelKey: await hkdf(crypto, secret, SALT, text.encode("tunnel"), 32) };
}

function same(left: Uint8Array, right: Uint8Array): boolean {
  if (left.length !== right.length) return false;
  let difference = 0;
  for (let index = 0; index < left.length; index += 1) difference |= left[index] ^ right[index];
  return difference === 0;
}

/** One direction's key and the number of the next record (a plain number: Hermes is not asked for BigInt). */
class Direction {
  next = 0;
  constructor(readonly key: Uint8Array) {}
}

/** An agreed connection: records sealed one way and opened the other, in order. */
export class SealedChannel {
  private constructor(private readonly crypto: RelayCrypto, private readonly out: Direction, private readonly in_: Direction) {}

  static async agreed(crypto: RelayCrypto, tunnelKey: Uint8Array, phoneNonce: Uint8Array, desktopNonce: Uint8Array, side: "phone" | "desktop"): Promise<SealedChannel> {
    const salt = concat(phoneNonce, desktopNonce);
    const toDesktop = new Direction(await hkdf(crypto, tunnelKey, salt, text.encode("phone to desktop"), 32));
    const toPhone = new Direction(await hkdf(crypto, tunnelKey, salt, text.encode("desktop to phone"), 32));
    return side === "phone" ? new SealedChannel(crypto, toDesktop, toPhone) : new SealedChannel(crypto, toPhone, toDesktop);
  }

  private static header(number: number): Uint8Array {
    const head = new Uint8Array(9);
    head[0] = RECORD;
    const view = new DataView(head.buffer);
    view.setUint32(1, Math.floor(number / 2 ** 32));
    view.setUint32(5, number % 2 ** 32);
    return head;
  }

  async seal(plain: Uint8Array): Promise<Uint8Array> {
    const head = SealedChannel.header(this.out.next);
    this.out.next += 1;
    return concat(head, await this.crypto.seal(this.out.key, plain, head));
  }

  /** The next record's contents; anything else -- another number, a changed byte -- ends the channel. */
  async open(record: Uint8Array): Promise<Uint8Array> {
    if (record.length < 9 + 12 + 16 || record[0] !== RECORD) throw new RelaySealError("Not a sealed record");
    const head = record.slice(0, 9);
    const view = new DataView(head.buffer);
    const number = view.getUint32(1) * 2 ** 32 + view.getUint32(5);
    if (number !== this.in_.next) throw new RelaySealError(`Record ${number} out of order; expected ${this.in_.next}`);
    let plain: Uint8Array;
    try { plain = await this.crypto.open(this.in_.key, record.slice(9), head); }
    catch { throw new RelaySealError("A record did not open"); }
    this.in_.next += 1;
    return plain;
  }
}

/** The phone's first message on a connection: hello, with its nonce. */
export function phoneHello(crypto: RelayCrypto): { hello: Uint8Array; nonce: Uint8Array } {
  const nonce = crypto.random(NONCE);
  return { hello: concat(new Uint8Array([HELLO, VERSION]), nonce), nonce };
}

/**
 * The desktop's answer to a hello: its own nonce, and a tag that proves it
 * holds the tunnel key before the phone sends anything of its own.
 */
export async function desktopWelcome(crypto: RelayCrypto, tunnelKey: Uint8Array, hello: Uint8Array): Promise<{ welcome: Uint8Array; channel: SealedChannel }> {
  if (hello.length !== 2 + NONCE || hello[0] !== HELLO) throw new RelaySealError("Not a hello");
  if (hello[1] !== VERSION) throw new RelaySealError(`Relay protocol ${hello[1]} is not ${VERSION}`);
  const phoneNonce = hello.slice(2);
  const desktopNonce = crypto.random(NONCE);
  const tag = await hmac(crypto, tunnelKey, concat(text.encode("welcome"), phoneNonce, desktopNonce));
  return {
    welcome: concat(new Uint8Array([WELCOME, VERSION]), desktopNonce, tag),
    channel: await SealedChannel.agreed(crypto, tunnelKey, phoneNonce, desktopNonce, "desktop"),
  };
}

/** The phone's check of the desktop's welcome; a wrong key or a stranger fails here. */
export async function phoneAccepts(crypto: RelayCrypto, tunnelKey: Uint8Array, phoneNonce: Uint8Array, welcome: Uint8Array): Promise<SealedChannel> {
  if (welcome.length !== 2 + NONCE + 32 || welcome[0] !== WELCOME) throw new RelaySealError("Not a welcome");
  if (welcome[1] !== VERSION) throw new RelaySealError(`Relay protocol ${welcome[1]} is not ${VERSION}`);
  const desktopNonce = welcome.slice(2, 2 + NONCE);
  const expected = await hmac(crypto, tunnelKey, concat(text.encode("welcome"), phoneNonce, desktopNonce));
  if (!same(expected, welcome.slice(2 + NONCE))) throw new RelaySealError("The desktop did not prove the pairing key");
  return SealedChannel.agreed(crypto, tunnelKey, phoneNonce, desktopNonce, "phone");
}
