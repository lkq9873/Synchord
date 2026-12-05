export * from "../../../../packages/phone-client/gateway";
import { refusalWords, type DeviceStore, type StoredDevice } from "../../../../packages/phone-client/gateway";
import type { Locale } from "../i18n";
import { serviceMessage } from "../serviceText";
import { isPhoneLanguage, type PhoneLanguage } from "./phoneLocale";

const DATABASE = "synchord-phone";
const TABLE = "device";
const KEY = "current";
/** Read by the service worker too (phone/public/sw.js). */
const LANGUAGE_KEY = "language";

function openDatabase(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const opening = indexedDB.open(DATABASE, 1);
    opening.onupgradeneeded = () => opening.result.createObjectStore(TABLE);
    opening.onsuccess = () => resolve(opening.result);
    opening.onerror = () => reject(opening.error ?? new Error("IndexedDB is not available"));
  });
}

function transact<T>(mode: IDBTransactionMode, work: (store: IDBObjectStore) => IDBRequest): Promise<T> {
  return openDatabase().then((database) => new Promise<T>((resolve, reject) => {
    const transaction = database.transaction(TABLE, mode);
    const request = work(transaction.objectStore(TABLE));
    transaction.oncomplete = () => { database.close(); resolve(request.result as T); };
    transaction.onerror = () => { database.close(); reject(transaction.error ?? new Error("IndexedDB failed")); };
    transaction.onabort = () => { database.close(); reject(transaction.error ?? new Error("IndexedDB aborted")); };
  }));
}

/** The phone's IndexedDB: the token never goes to localStorage or a cookie. */
export const indexedDeviceStore: DeviceStore = {
  async load() {
    const stored = await transact<StoredDevice | undefined>("readonly", (store) => store.get(KEY));
    return stored && typeof stored.token === "string" ? stored : undefined;
  },
  async save(device) {
    await transact("readwrite", (store) => store.put(device, KEY));
  },
  async forget() {
    await transact("readwrite", (store) => store.delete(KEY));
  },
};

/**
 * The language chosen on the phone, kept beside its pairing (and kept when
 * the pairing goes), where the service worker reads it for notifications.
 */
export const indexedLanguageStore = {
  async load(): Promise<PhoneLanguage> {
    const stored = await transact<unknown>("readonly", (store) => store.get(LANGUAGE_KEY));
    return isPhoneLanguage(stored) ? stored : "auto";
  },
  async save(language: PhoneLanguage): Promise<void> {
    await transact("readwrite", (store) => store.put(language, LANGUAGE_KEY));
  },
};

/** A store kept in memory, for tests and a browser without IndexedDB. */
export function memoryDeviceStore(initial?: StoredDevice): DeviceStore {
  let device = initial;
  return {
    async load() { return device; },
    async save(next) { device = next; },
    async forget() { device = undefined; },
  };
}

/**
 * A refusal in the reader's language: what the desktop's gateway or the
 * service said, from serviceText.ts where it is known, as said otherwise.
 */
export function refusalIn(locale: Locale, cause: unknown, unknown: string): string {
  return serviceMessage(locale, refusalWords(cause, unknown));
}
