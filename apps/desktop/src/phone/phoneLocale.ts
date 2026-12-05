import type { Locale } from "../i18n";

/** The language chosen on the phone: one of the page's, or the phone's own. */
export type PhoneLanguage = "auto" | Locale;
export const PHONE_LANGUAGES: readonly PhoneLanguage[] = ["auto", "en", "zh-Hans", "ja"];

export function isPhoneLanguage(value: unknown): value is PhoneLanguage {
  return typeof value === "string" && (PHONE_LANGUAGES as readonly string[]).includes(value);
}

/**
 * The page's language: the one chosen on the phone, else the phone's own --
 * Chinese or Japanese when it asks for them.
 */
export function phoneLocale(languages: readonly string[], chosen: PhoneLanguage = "auto"): Locale {
  if (chosen !== "auto") return chosen;
  for (const language of languages) {
    const lower = language.toLowerCase();
    if (lower.startsWith("zh")) return "zh-Hans";
    if (lower.startsWith("ja")) return "ja";
    if (lower.startsWith("en")) return "en";
  }
  return "en";
}
