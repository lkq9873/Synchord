import { AESEncryptionKey, AESSealedData, CryptoDigestAlgorithm, aesDecryptAsync, aesEncryptAsync, digest, getRandomBytes } from "expo-crypto";
import type { RelayCrypto } from "../../../../packages/phone-client/relay/sealing";

/**
 * The relay's cryptography on Android: Expo's own, done natively, as
 * the app's encrypted stores already use it. A sealed record is Expo's
 * combined form -- nonce, ciphertext, tag -- which is the desktop's too.
 */
export function expoRelayCrypto(): RelayCrypto {
  // Each direction's key is one array for its connection's life: imported once.
  const keys = new WeakMap<Uint8Array, Promise<AESEncryptionKey>>();
  const key = (bytes: Uint8Array) => {
    let imported = keys.get(bytes);
    if (!imported) { imported = AESEncryptionKey.import(bytes); keys.set(bytes, imported); }
    return imported;
  };
  return {
    random: (length) => getRandomBytes(length),
    sha256: async (data) => new Uint8Array(await digest(CryptoDigestAlgorithm.SHA256, new Uint8Array(data))),
    // A fresh random 12-byte nonce is Expo's default.
    seal: async (secret, plain, aad) => (await aesEncryptAsync(plain, await key(secret), { additionalData: aad })).combined(),
    open: async (secret, sealed, aad) => aesDecryptAsync(AESSealedData.fromCombined(sealed), await key(secret), { additionalData: aad }),
  };
}
