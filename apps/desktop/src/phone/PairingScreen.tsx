import { useEffect, useRef, useState } from "react";

import { useUiText } from "../locale";
import { GatewayError, groupPairingCode, normalizePairingCode, pairDevice, type StoredDevice } from "./gateway";
import { LanguagePicker } from "./LanguagePicker";
import type { PhoneLanguage } from "./phoneLocale";

/**
 * A pairing link's code (`#pair=<code>`, or `?pair=<code>` once an iPhone's
 * Safari reloaded with it), taken out of the address at once -- except in
 * an iPhone's Safari, whose address the Home Screen app may start from.
 */
export function takePairingCode(): string | undefined {
  const match = /^#pair=([0-9A-Za-z-]+)$/.exec(location.hash) ?? /^\?pair=([0-9A-Za-z-]+)$/.exec(location.search);
  if (!match) return undefined;
  if (!(location.search && handsOff())) history.replaceState(null, "", location.pathname);
  return groupPairingCode(match[1]);
}

/**
 * An iPhone's Safari opened from the QR link reloads with the code in the
 * query, so the computer returns the page with its manifest link already
 * carrying it (iOS may read the manifest before any script runs) and the
 * address carries it too: the Home Screen app starts from one or the other.
 * True while the page goes.
 */
export function handOffReload(go: (url: string) => void = (url) => location.replace(url)): boolean {
  const code = /^#pair=([0-9A-Za-z-]+)$/.exec(location.hash)?.[1];
  if (!code || !handsOff() || normalizePairingCode(code).length !== 12) return false;
  go(`${location.pathname}?pair=${normalizePairingCode(code)}`);
  return true;
}

/** The address and the manifest without a code, once Safari is the phone's choice after all. */
function forgetHandOff(): void {
  if (location.search) history.replaceState(null, "", location.pathname);
  const link = document.querySelector<HTMLLinkElement>('link[rel="manifest"]');
  const href = link?.getAttribute("href");
  if (link && href?.includes("?")) link.setAttribute("href", href.slice(0, href.indexOf("?")));
}

/** What a phone is called until its owner says: its kind, where the browser tells. */
export function deviceKind(fallback: string, agent = navigator.userAgent, touchPoints = navigator.maxTouchPoints ?? 0): string {
  if (/iPhone/.test(agent)) return "iPhone";
  // iPadOS asks for desktop pages, as a Mac with a touch screen.
  if (/iPad/.test(agent) || (/Macintosh/.test(agent) && touchPoints > 1)) return "iPad";
  return /Android/.test(agent) ? "Android" : fallback;
}

/** Installed to the Home Screen: only there can iOS show notifications. */
export function standalone(): boolean {
  return (typeof matchMedia === "function" && matchMedia("(display-mode: standalone)").matches)
    || (navigator as Navigator & { standalone?: boolean }).standalone === true;
}

/** An iPhone or iPad, whose Home Screen app keeps storage apart from Safari. */
function appleMobile(): boolean {
  const kind = deviceKind("");
  return kind === "iPhone" || kind === "iPad";
}

/** Where the Home Screen app is still to be added: an iPhone's or iPad's Safari. */
function handsOff(): boolean {
  return !standalone() && appleMobile();
}

/**
 * Points the page's manifest at one whose start page carries `code`, so the
 * Home Screen app added now opens with it (the gateway's `?pair=`); returns
 * the way back. iOS starts that app at the manifest's start page, with its own
 * storage: Safari's pairing would not come along, the code does.
 */
export function carryInManifest(code: string): () => void {
  const link = document.querySelector<HTMLLinkElement>('link[rel="manifest"]');
  if (!link) return () => undefined;
  const plain = new URL(link.getAttribute("href") ?? "/phone/manifest.webmanifest", location.href).pathname;
  link.setAttribute("href", `${plain}?pair=${normalizePairingCode(code)}`);
  return () => link.setAttribute("href", plain);
}

/** A pairing code, or a pairing link, as pasted. */
export function pastedPairingCode(text: string): string | undefined {
  const linked = /#pair=([0-9A-Za-z-]+)/.exec(text)?.[1];
  const code = normalizePairingCode(linked ?? text.trim());
  return code.length === 12 ? groupPairingCode(code) : undefined;
}

/**
 * Pairing: a code the desktop shows (Settings, then Phone), typed or carried
 * by its QR link, exchanged once for this phone's own token. On an iPhone's
 * Safari a carried code waits for the Home Screen app, which pairs itself
 * with it; that app, opened from its icon with the code, pairs at once.
 */
export function PairingScreen({ notice, carried: given, language = "auto", onLanguage, onPaired }: {
  notice?: string;
  /** The code a pairing link carried, taken from the address already. */
  carried?: string;
  language?: PhoneLanguage;
  onLanguage?: (language: PhoneLanguage) => void;
  onPaired: (device: StoredDevice) => Promise<void>;
}) {
  const text = useUiText().phone.pair;
  const [carried] = useState(() => given ?? takePairingCode());
  const [code, setCode] = useState(carried ?? "");
  const [name, setName] = useState(() => deviceKind(text.defaultName));
  const [working, setWorking] = useState(false);
  const [error, setError] = useState<string>();
  const [handOff, setHandOff] = useState(() => Boolean(carried) && handsOff());
  const complete = normalizePairingCode(code).length === 12 && name.trim().length > 0;

  // While Safari shows how to add the app, its manifest carries the code.
  useEffect(() => handOff && carried ? carryInManifest(carried) : undefined, [handOff, carried]);
  // Opened from the icon with the code it was added with: pair at once.
  const automatic = useRef(Boolean(carried) && standalone());
  useEffect(() => {
    if (!automatic.current) return;
    automatic.current = false;
    void pair(true);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- once, as the app opens
  }, []);

  async function pair(fromIcon = false) {
    if (!complete || working) return;
    setWorking(true);
    setError(undefined);
    try {
      const paired = await pairDevice(code, name);
      await onPaired({ token: paired.token, deviceId: paired.device.id, name: paired.device.name, serverId: paired.serverId });
    } catch (cause) {
      if (cause instanceof GatewayError) {
        setError(cause.code === "invalid_pairing_code" ? (fromIcon ? text.iconCodeSpent : text.invalid)
          : cause.code === "device_limit" ? text.limit
          : cause.code === "rate_limited" ? text.rateLimited(cause.retryAfterSeconds ?? 60)
          : text.failed(cause.message));
      } else {
        setError(text.failed(cause instanceof Error ? cause.message : String(cause)));
      }
      if (fromIcon) setCode("");
    } finally {
      setWorking(false);
    }
  }

  async function paste() {
    try {
      const pasted = pastedPairingCode(await navigator.clipboard.readText());
      if (pasted) setCode(pasted);
      else setError(text.pasteNothing);
    } catch { setError(text.pasteNothing); }
  }

  const languages = onLanguage && <LanguagePicker onChange={onLanguage} value={language} />;
  if (handOff) {
    return (
      <main className="phone-pairing">
        <img alt="" className="phone-pairing-mark" src="/phone/icons/icon-192.png" />
        <h1>{text.handOffTitle}</h1>
        <p className="phone-muted">{text.handOffWhy}</p>
        <ol className="phone-steps">
          <li>{text.handOffShare}</li>
          <li>{text.handOffOpen}</li>
        </ol>
        <p className="phone-hint">{text.handOffSoon}</p>
        <div className="phone-carried">
          <code>{code}</code>
          <button className="button ghost" onClick={() => void navigator.clipboard?.writeText(normalizePairingCode(code)).catch(() => undefined)} type="button">{text.copy}</button>
        </div>
        <p className="phone-muted">{text.handOffAdded}</p>
        <button className="button secondary phone-wide" onClick={() => { forgetHandOff(); setHandOff(false); }} type="button">{text.handOffHere}</button>
        {languages}
      </main>
    );
  }

  return (
    <main className="phone-pairing">
      <img alt="" className="phone-pairing-mark" src="/phone/icons/icon-192.png" />
      <h1>{text.title}</h1>
      {notice && <p className="phone-notice" role="status">{notice}</p>}
      <p className="phone-muted">{standalone() && appleMobile() ? text.introApp : text.intro}</p>
      {!standalone() && <p className="phone-hint">{text.install}</p>}
      <form onSubmit={(event) => { event.preventDefault(); void pair(); }}>
        <label className="phone-field">
          <span>{text.code}</span>
          <input
            autoCapitalize="characters"
            autoComplete="one-time-code"
            autoCorrect="off"
            className="phone-code-input"
            inputMode="text"
            maxLength={14}
            onChange={(event) => setCode(groupPairingCode(event.target.value.replace(/[^0-9A-Za-z]/g, "")))}
            placeholder="XXXX-XXXX-XXXX"
            spellCheck={false}
            value={code}
          />
        </label>
        {typeof navigator.clipboard?.readText === "function" && !code
          && <button className="button ghost phone-paste" onClick={() => void paste()} type="button">{text.paste}</button>}
        <label className="phone-field">
          <span>{text.name}</span>
          <input maxLength={80} onChange={(event) => setName(event.target.value)} value={name} />
        </label>
        {error && <p className="phone-error" role="alert">{error}</p>}
        <button className="button primary phone-wide" disabled={!complete || working} type="submit">{working ? text.connecting : text.connect}</button>
      </form>
      {languages}
    </main>
  );
}
