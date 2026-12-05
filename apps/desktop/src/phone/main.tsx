import { StrictMode, useCallback, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";

import { LocaleProvider } from "../locale";
import "../styles.css";
import "../workbench.css";
import "./phone.css";
import { indexedLanguageStore } from "./gateway";
import { guardLinks } from "./links";
import { handOffReload } from "./PairingScreen";
import { PhoneApp } from "./PhoneApp";
import { phoneLocale, type PhoneLanguage } from "./phoneLocale";

// Light or dark as the phone is set, following it when it changes.
const light = matchMedia("(prefers-color-scheme: light)");
const theme = () => { document.documentElement.dataset.theme = light.matches ? "light" : "dark"; };
theme();
light.addEventListener("change", theme);
guardLinks();

if (import.meta.env.PROD && "serviceWorker" in navigator) {
  void navigator.serviceWorker.register("/phone/sw.js", { scope: "/phone/" }).catch(() => undefined);
  // A tapped notification names the conversation to open.
  navigator.serviceWorker.addEventListener("message", (event) => {
    const data = event.data as { type?: string; url?: string } | undefined;
    if (data?.type === "open" && typeof data.url === "string") {
      const target = new URL(data.url, location.origin);
      if (target.origin === location.origin && target.pathname === location.pathname) location.hash = target.hash;
    }
  });
}

/** The language chosen on the phone, else the phone's own; kept where the service worker reads it. */
function PhoneRoot({ initial }: { initial: PhoneLanguage }) {
  const [language, setLanguage] = useState(initial);
  const locale = phoneLocale(navigator.languages?.length ? navigator.languages : [navigator.language], language);
  useEffect(() => { document.documentElement.lang = locale; }, [locale]);
  const choose = useCallback((next: PhoneLanguage) => {
    setLanguage(next);
    void indexedLanguageStore.save(next).catch(() => undefined);
  }, []);
  return (
    <LocaleProvider locale={locale}>
      <PhoneApp language={language} onLanguage={choose} />
    </LocaleProvider>
  );
}

// An iPhone's Safari from the QR link reloads once with the code where the
// Home Screen app can find it; nothing is drawn meanwhile.
if (!handOffReload()) {
  void indexedLanguageStore.load().catch((): PhoneLanguage => "auto").then((initial) => {
    createRoot(document.getElementById("root")!).render(
      <StrictMode>
        <PhoneRoot initial={initial} />
      </StrictMode>,
    );
  });
}
