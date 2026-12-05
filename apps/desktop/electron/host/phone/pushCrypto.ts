import { createCipheriv, createECDH, createPrivateKey, hkdfSync, randomBytes, sign, createPublicKey, verify } from "node:crypto";

export type VapidKey = { publicKey: string; privateKey: string };
export function generateVapidKey(): VapidKey {
  const key = createECDH("prime256v1"); key.generateKeys();
  // ECDH omits leading zero octets; stored/JWK scalars must be exactly 32 bytes.
  const scalar = key.getPrivateKey(), privateKey = Buffer.alloc(32);
  scalar.copy(privateKey, privateKey.length - scalar.length);
  return { publicKey: key.getPublicKey().toString("base64url"), privateKey: privateKey.toString("base64url") };
}
export function validVapidKey(value: VapidKey): boolean {
  try {
    const key = createECDH("prime256v1"); key.setPrivateKey(base64url(value.privateKey, 32));
    return key.getPublicKey().equals(base64url(value.publicKey, 65));
  } catch { return false; }
}
export function base64url(value: unknown, size: number): Buffer {
  if (typeof value !== "string" || !/^[A-Za-z0-9_-]+$/.test(value)) throw new Error("Invalid push key");
  const bytes = Buffer.from(value, "base64url");
  if (bytes.length !== size || bytes.toString("base64url") !== value) throw new Error("Invalid push key");
  return bytes;
}
export function receiverKey(value: unknown): Buffer {
  const key = base64url(value, 65);
  if (key[0] !== 4) throw new Error("Invalid push point");
  const probe = createECDH("prime256v1"); probe.generateKeys(); probe.computeSecret(key); return key;
}
/** RFC 8291 + RFC 8188: a single final record, no padding beyond delimiter 2.
 * Deterministic material is used only by public RFC test vectors. */
export function encryptPush(plaintext: Buffer, receiver: Buffer, auth: Buffer,
  material?: { privateKey: Buffer; salt: Buffer }): Buffer {
  if (plaintext.length > 2048 || auth.length !== 16) throw new Error("Invalid push payload");
  const sender = createECDH("prime256v1");
  if (material) sender.setPrivateKey(material.privateKey); else sender.generateKeys();
  const salt = material?.salt ?? randomBytes(16);
  if (salt.length !== 16) throw new Error("Invalid push salt");
  const publicKey = sender.getPublicKey();
  const ikm = Buffer.from(hkdfSync("sha256", sender.computeSecret(receiver), auth,
    Buffer.concat([Buffer.from("WebPush: info\0"), receiver, publicKey]), 32));
  const cek = Buffer.from(hkdfSync("sha256", ikm, salt, Buffer.from("Content-Encoding: aes128gcm\0"), 16));
  const nonce = Buffer.from(hkdfSync("sha256", ikm, salt, Buffer.from("Content-Encoding: nonce\0"), 12));
  const header = Buffer.alloc(86); salt.copy(header); header.writeUInt32BE(4096, 16); header[20] = 65; publicKey.copy(header, 21);
  const cipher = createCipheriv("aes-128-gcm", cek, nonce);
  const content = Buffer.concat([cipher.update(Buffer.concat([plaintext, Buffer.from([2])])), cipher.final(), cipher.getAuthTag()]);
  return Buffer.concat([header, content]);
}
export type VapidCache = { origin: string; subject: string; mintedAt: number; expiresAt: number; value: string };
export function validVapidCache(cache: VapidCache, key: VapidKey): boolean {
  try {
    if (cache.origin !== "https://web.push.apple.com" || !Number.isSafeInteger(cache.mintedAt) || cache.mintedAt < 0
      || !Number.isSafeInteger(cache.expiresAt) || cache.expiresAt <= cache.mintedAt || cache.expiresAt - cache.mintedAt > 3600000) return false;
    const match = /^vapid t=([A-Za-z0-9_-]+)\.([A-Za-z0-9_-]+)\.([A-Za-z0-9_-]+), k=([A-Za-z0-9_-]+)$/.exec(cache.value);
    if (!match || match[4] !== key.publicKey) return false;
    const header = JSON.parse(Buffer.from(match[1], "base64url").toString()), body = JSON.parse(Buffer.from(match[2], "base64url").toString());
    const publicKey = base64url(key.publicKey, 65);
    return header.alg === "ES256" && header.typ === "JWT" && body.aud === cache.origin && body.sub === cache.subject && body.exp * 1000 === cache.expiresAt
      && verify("sha256", Buffer.from(`${match[1]}.${match[2]}`), { key: createPublicKey({ format: "jwk", key: { kty: "EC", crv: "P-256",
        x: publicKey.subarray(1,33).toString("base64url"), y: publicKey.subarray(33).toString("base64url") } }), dsaEncoding: "ieee-p1363" }, base64url(match[3], 64));
  } catch { return false; }
}
export class VapidSigner {
  constructor(private readonly key: VapidKey, private cache?: VapidCache) {}
  cached(): VapidCache | undefined { return this.cache ? { ...this.cache } : undefined; }
  authorization(origin: string, subject: string, now: number): string {
    const prior = this.cache;
    if (prior && prior.origin === origin && prior.subject === subject && now >= prior.mintedAt && now < prior.expiresAt) return prior.value;
    const publicKey = base64url(this.key.publicKey, 65);
    const privateKey = createPrivateKey({ format: "jwk", key: { kty: "EC", crv: "P-256",
      x: publicKey.subarray(1, 33).toString("base64url"), y: publicKey.subarray(33).toString("base64url"), d: this.key.privateKey } });
    const expiresAt = (Math.floor(now / 1000) + 3600) * 1000;
    const header = Buffer.from(JSON.stringify({ typ: "JWT", alg: "ES256" })).toString("base64url");
    const body = Buffer.from(JSON.stringify({ aud: origin, exp: expiresAt / 1000, sub: subject })).toString("base64url");
    const input = `${header}.${body}`;
    const signature = sign("sha256", Buffer.from(input), { key: privateKey, dsaEncoding: "ieee-p1363" }).toString("base64url");
    const value = `vapid t=${input}.${signature}, k=${this.key.publicKey}`;
    this.cache = { origin, subject, mintedAt: now, expiresAt, value }; return value;
  }
}
