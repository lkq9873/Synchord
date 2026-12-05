import type { RelayCrypto } from "./sealing";

/** `RelayCrypto` on WebCrypto: the desktop host (Node) and tests. */
export function webRelayCrypto(subtle: SubtleCrypto = globalThis.crypto.subtle): RelayCrypto {
  const key = (raw: Uint8Array, usage: KeyUsage) => subtle.importKey("raw", raw as BufferSource, "AES-GCM", false, [usage]);
  return {
    random: (length) => globalThis.crypto.getRandomValues(new Uint8Array(length)),
    sha256: async (data) => new Uint8Array(await subtle.digest("SHA-256", data as BufferSource)),
    seal: async (raw, plain, aad) => {
      const nonce = globalThis.crypto.getRandomValues(new Uint8Array(12));
      const sealed = new Uint8Array(await subtle.encrypt({ name: "AES-GCM", iv: nonce, additionalData: aad as BufferSource }, await key(raw, "encrypt"), plain as BufferSource));
      const out = new Uint8Array(12 + sealed.length); out.set(nonce); out.set(sealed, 12);
      return out;
    },
    open: async (raw, sealed, aad) => new Uint8Array(await subtle.decrypt({ name: "AES-GCM", iv: sealed.slice(0, 12), additionalData: aad as BufferSource }, await key(raw, "decrypt"), sealed.slice(12) as BufferSource)),
  };
}
