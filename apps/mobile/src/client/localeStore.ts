import * as SecureStore from "expo-secure-store";
import type { Locale } from "../../../desktop/src/i18n";

const KEY = "synchord.phone.locale.v1";
const OPTIONS: SecureStore.SecureStoreOptions = { keychainService: "synchord.phone.preferences" };
const known = (value: unknown): value is Locale => value === "zh-Hans" || value === "en" || value === "ja";

/** The language chosen in the app. Not a secret; SecureStore is this app's only key-value store. */
export const localeStore = {
  async load(): Promise<Locale | undefined> {
    try { const value = await SecureStore.getItemAsync(KEY, OPTIONS); return known(value) ? value : undefined; } catch { return undefined; }
  },
  async save(locale: Locale): Promise<void> {
    try { await SecureStore.setItemAsync(KEY, locale, OPTIONS); } catch { /* The choice still applies until the app restarts. */ }
  },
};
