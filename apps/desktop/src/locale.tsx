import { createContext, useContext, type ReactNode } from "react";

import { uiTextFor, type Locale, type UiText } from "./i18n";

const LocaleContext = createContext<Locale>("en");

export function LocaleProvider({ locale, children }: { locale: Locale; children: ReactNode }) {
  return <LocaleContext.Provider value={locale}>{children}</LocaleContext.Provider>;
}

export function useLocale(): Locale {
  return useContext(LocaleContext);
}

export function useUiText(): UiText {
  return uiTextFor(useContext(LocaleContext));
}
