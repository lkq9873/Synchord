import { createECDH, createPublicKey, verify, webcrypto } from "node:crypto";
import { describe, expect, it, vi } from "vitest";
import { base64url, encryptPush, generateVapidKey, receiverKey, validVapidCache, validVapidKey, VapidSigner } from "./pushCrypto";
import { subscriptionParams } from "./pushPolicy";
import { publicAddress, resolvePushAddress } from "./pushTransport";

import { decryptPush, pushSubscription } from "./testPush";
describe("Web Push crypto and network policy", () => {
  it("pads a short ECDH private scalar for persistent state and ES256 JWK signing", () => {
    const generated = vi.spyOn(Object.getPrototypeOf(createECDH("prime256v1")), "generateKeys").mockImplementation(function (this: ReturnType<typeof createECDH>) {
      // Scalar 1 is a public deterministic fixture, never a production key.
      this.setPrivateKey(Buffer.from([1])); return this.getPublicKey();
    });
    try {
      const key = generateVapidKey(); expect(base64url(key.privateKey, 32)).toEqual(Buffer.concat([Buffer.alloc(31), Buffer.from([1])]));
      expect(validVapidKey(key)).toBe(true); const signer = new VapidSigner(key);
      signer.authorization("https://web.push.apple.com", "https://phone.example.ts.net/phone/", 1000);
      expect(validVapidCache(signer.cached()!, key)).toBe(true);
    } finally { generated.mockRestore(); }
  });
  it("matches the public RFC 8291 Appendix A ciphertext and 86-byte header", () => {
    // These are published RFC test vectors, not user keys or credentials.
    const receiver = Buffer.from("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4", "base64url");
    const body = encryptPush(Buffer.from("When I grow up, I want to be a watermelon"), receiver,
      Buffer.from("BTBZMqHH6r4Tts7J_aSIgg", "base64url"), { privateKey: Buffer.from("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw", "base64url"), salt: Buffer.from("DGv6ra1nlYgDCS1FRnbzlw", "base64url") });
    expect(body.subarray(0, 86).toString("base64url")).toBe("DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8");
    expect(body.subarray(86).toString("base64url")).toBe("8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEsbI_0LpXMuGvnzQ");
  });
  it("uses fresh ephemeral keys/salts and produces a decryptable final record within capacity", () => {
    const f = pushSubscription(), text = Buffer.from("Private fixture payload");
    const first = encryptPush(text, f.receiver.getPublicKey(), f.auth), second = encryptPush(text, f.receiver.getPublicKey(), f.auth);
    expect(first.equals(second)).toBe(false); expect(decryptPush(first, f.receiver, f.auth).equals(text)).toBe(true);
    expect(first.readUInt32BE(16)).toBe(4096); expect(first[20]).toBe(65);
    const tampered = Buffer.from(first); tampered[100] ^= 1; expect(() => decryptPush(tampered, f.receiver, f.auth)).toThrow();
    expect(() => encryptPush(Buffer.alloc(2049), f.receiver.getPublicKey(), f.auth)).toThrow("payload");
  });
  it("signs 64-byte ES256 JWTs verifiable with Node and WebCrypto and reuses them across restart", async () => {
    const key = generateVapidKey(); expect(validVapidKey(key)).toBe(true);
    const signer = new VapidSigner(key), auth = signer.authorization("https://web.push.apple.com", "https://phone.example.ts.net/phone/", 1000);
    const [header, body, signature] = auth.split("t=")[1].split(",")[0].split(".");
    const publicKey = base64url(key.publicKey, 65), jwk = { kty: "EC", crv: "P-256", x: publicKey.subarray(1,33).toString("base64url"), y: publicKey.subarray(33).toString("base64url") };
    expect(JSON.parse(Buffer.from(body, "base64url").toString())).toEqual({ aud: "https://web.push.apple.com", exp: 3601, sub: "https://phone.example.ts.net/phone/" });
    expect(base64url(signature, 64).length).toBe(64);
    expect(verify("sha256", Buffer.from(`${header}.${body}`), { key: createPublicKey({ key: jwk, format: "jwk" }), dsaEncoding: "ieee-p1363" }, Buffer.from(signature, "base64url"))).toBe(true);
    const webKey = await webcrypto.subtle.importKey("jwk", jwk, { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
    expect(await webcrypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, webKey, Buffer.from(signature, "base64url"), Buffer.from(`${header}.${body}`))).toBe(true);
    const cache = signer.cached()!; expect(validVapidCache(cache, key)).toBe(true);
    expect(new VapidSigner(key, cache).authorization(cache.origin, cache.subject, 2000)).toBe(auth);
    expect(signer.authorization(cache.origin, cache.subject, 3601000)).not.toBe(auth);
    expect(validVapidCache({ ...cache, subject: "https://other.example.ts.net/phone/" }, key)).toBe(false);
  });
  it("rejects unsupported destinations, extra fields, malformed points/auth and expired subscriptions", () => {
    const f = pushSubscription(), p = f.params;
    expect(subscriptionParams(p, 0)).toEqual(p);
    for (const endpoint of ["http://web.push.apple.com/fixture", "https://web.push.apple.com:444/fixture", "https://web.push.apple.com.evil.invalid/fixture", "https://127.0.0.1/fixture", "https://web.push.apple.com/fixture#secret", "https://user@web.push.apple.com/fixture", "https://fcm.googleapis.com/fixture", "https://web.push.apple.com/"]) {
      expect(() => subscriptionParams({ ...p, subscription: { ...p.subscription, endpoint } }, 0)).toThrow();
    }
    for (const patch of [{ expirationTime: 0 }, { keys: { ...p.subscription.keys, auth: "invalid" } }, { keys: { ...p.subscription.keys, p256dh: Buffer.alloc(65).toString("base64url") } }, { extra: true }]) expect(() => subscriptionParams({ ...p, subscription: { ...p.subscription, ...patch } }, 0)).toThrow();
    expect(() => receiverKey(Buffer.alloc(65).toString("base64url"))).toThrow();
    expect(() => subscriptionParams({ ...p, notifications: { approval: true } }, 0)).toThrow();
  });
  it.each(["0.0.0.0", "10.0.0.1", "100.64.0.1", "127.0.0.1", "169.254.169.254", "172.16.0.1", "192.0.2.1", "192.168.1.1", "198.18.0.1", "224.1.1.1", "255.255.255.255", "::1", "::ffff:127.0.0.1", "fc00::1", "fe80::1", "ff02::1", "2001:db8::1", "2002:7f00:1::", "3fff::1"])("rejects nonpublic resolution %s", (address) => expect(publicAddress(address)).toBe(false));
  it("pins public addresses and fails a mixed/rebound DNS answer before making a request", async () => {
    expect(publicAddress("17.1.2.3")).toBe(true); expect(publicAddress("2620:149::1")).toBe(true);
    const resolve = (values: { address: string; family: number }[]) => async () => values;
    expect(await resolvePushAddress(resolve([{ address: "17.1.2.3", family: 4 }]))).toEqual({ address: "17.1.2.3", family: 4 });
    await expect(resolvePushAddress(resolve([{ address: "17.1.2.3", family: 4 }, { address: "127.0.0.1", family: 4 }]))).rejects.toThrow("resolution");
    await expect(resolvePushAddress(resolve([]))).rejects.toThrow("resolution");
  });
});
