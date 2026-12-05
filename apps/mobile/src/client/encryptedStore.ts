import { AESEncryptionKey, AESSealedData, aesDecryptAsync, aesEncryptAsync } from "expo-crypto";
import { Directory, File, Paths } from "expo-file-system";
import * as SecureStore from "expo-secure-store";

/** App-owned, authenticated files; no plaintext or pairing token is written. */
export function encryptedStore<T>(config: { key: string; service: string; folder: string; file: string; aad: string; limit: number;
  failure(reason: "invalid" | "storage"): Error }) {
  const options = { keychainService: config.service }, aad = new TextEncoder().encode(config.aad);
  const folder = new Directory(Paths.document, config.folder), file = new File(folder, config.file);
  let serial: Promise<unknown> = Promise.resolve();
  const queue = <V>(work: () => Promise<V>): Promise<V> => { const next = serial.then(work); serial = next.catch(() => undefined); return next; };
  return {
    load: () => queue(async (): Promise<unknown> => {
      if (!file.exists) return undefined;
      if (!Number.isSafeInteger(file.size) || file.size < 28 || file.size > config.limit) throw config.failure("invalid");
      const encoded = await SecureStore.getItemAsync(config.key, options);
      if (!encoded) throw config.failure("storage");
      const key = await AESEncryptionKey.import(encoded, "hex"), bytes = await file.bytes();
      if (bytes.length > config.limit) throw config.failure("invalid");
      const plain = await aesDecryptAsync(AESSealedData.fromCombined(bytes), key, { additionalData: aad });
      return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(plain));
    }),
    save: (record: T) => queue(async () => {
      const plain = new TextEncoder().encode(JSON.stringify(record));
      if (plain.length + 28 > config.limit) throw config.failure("invalid");
      const encoded = await SecureStore.getItemAsync(config.key, options);
      const key = encoded ? await AESEncryptionKey.import(encoded, "hex") : await AESEncryptionKey.generate(256);
      if (!encoded) await SecureStore.setItemAsync(config.key, await key.encoded("hex"), options);
      const sealed = await aesEncryptAsync(plain, key, { additionalData: aad });
      folder.create({ intermediates: true, idempotent: true });
      const temporary = new File(folder, `${config.file}.next`);
      temporary.write(await sealed.combined());
      await temporary.move(file, { overwrite: true });
    }),
    clear: () => queue(async () => {
      // Destroy the key first. An interrupted erase cannot revive the old file.
      await SecureStore.deleteItemAsync(config.key, options);
      if (folder.exists) folder.delete();
    }),
  };
}
