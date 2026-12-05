import * as SecureStore from "expo-secure-store";
import { readPairing, type PairingStore } from "./pairing";

const KEY = "synchord.phone.pairing.v1";
const OPTIONS: SecureStore.SecureStoreOptions = { keychainService: "synchord.phone.pairing" };

/** Android Keystore-backed storage; no localStorage or general file fallback. */
export const pairingStore: PairingStore = {
  async load() {
    const value = await SecureStore.getItemAsync(KEY, OPTIONS);
    return value === null ? undefined : readPairing(value);
  },
  async save(device) {
    await SecureStore.setItemAsync(KEY, JSON.stringify(readPairing(JSON.stringify(device))), OPTIONS);
  },
  async forget() { await SecureStore.deleteItemAsync(KEY, OPTIONS); },
};
