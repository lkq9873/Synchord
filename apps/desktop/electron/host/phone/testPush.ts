import { createCipheriv, createDecipheriv, createECDH, hkdfSync, randomBytes } from "node:crypto";
import type { PushEncryption } from "./pushStore";
export function decryptPush(body: Buffer, receiver: ReturnType<typeof createECDH>, auth: Buffer): Buffer {
  const salt = body.subarray(0, 16), sender = body.subarray(21, 86), ikm = Buffer.from(hkdfSync("sha256", receiver.computeSecret(sender), auth,
    Buffer.concat([Buffer.from("WebPush: info\0"), receiver.getPublicKey(), sender]), 32));
  const cek = Buffer.from(hkdfSync("sha256", ikm, salt, Buffer.from("Content-Encoding: aes128gcm\0"), 16));
  const nonce = Buffer.from(hkdfSync("sha256", ikm, salt, Buffer.from("Content-Encoding: nonce\0"), 12));
  const cipher = createDecipheriv("aes-128-gcm", cek, nonce); cipher.setAuthTag(body.subarray(-16));
  const value = Buffer.concat([cipher.update(body.subarray(86, -16)), cipher.final()]);
  if (value.at(-1) !== 2) throw new Error("Invalid final record"); return value.subarray(0, -1);
}
export function pushSubscription(endpoint = "https://web.push.apple.com/fixture") {
  const receiver = createECDH("prime256v1"); receiver.generateKeys(); const auth = randomBytes(16);
  return { receiver, auth, params: { subscription: { endpoint, expirationTime: null as number | null,
    keys: { p256dh: receiver.getPublicKey().toString("base64url"), auth: auth.toString("base64url") } },
    notifications: { approval: true, input: true, turnCompleted: true } } };
}

export function testEncryption(): PushEncryption & { setAvailable(value: boolean): void } {
  const key = randomBytes(32); let available = true;
  return { available: () => available, setAvailable(value) { available = value; },
    encrypt(text) { const nonce = randomBytes(12), cipher = createCipheriv("aes-256-gcm", key, nonce);
      return Buffer.concat([nonce, cipher.update(text, "utf8"), cipher.final(), cipher.getAuthTag()]); },
    decrypt(bytes) { const cipher = createDecipheriv("aes-256-gcm", key, bytes.subarray(0,12)); cipher.setAuthTag(bytes.subarray(-16));
      return Buffer.concat([cipher.update(bytes.subarray(12,-16)), cipher.final()]).toString("utf8"); } };
}
