import { useEffect, useId, useMemo, useRef, useState } from "react";

import { InfoTip } from "./InfoTip";
import { useLocale, useUiText } from "./locale";
import type { PhoneConfiguration, PhoneLocalStatus, PhonePairingCode, PhoneFcmImport } from "./phoneContract";
import {
  onPhoneStatus, phoneCancelPairingCode, phoneConfigure, phoneCreatePairingCode, phoneGetStatus, phoneRemoveRelay,
  phoneRevokeDevice, phoneSetUpRelay, phonePrepareFcmSender, phoneConfirmFcmSender, phoneCancelFcmSender, phoneRemoveFcmSender,
} from "./phoneHost";
import { relayOrigin } from "../../../packages/phone-client/relay/pairingLink";
import { qrCode, qrPath } from "./qrCode";
import { serviceMessage } from "./serviceText";
import { sinceWords } from "./relativeTime";

const RELAY_EXAMPLE = "https://synchord-relay.your-name.workers.dev";

/** Minutes and seconds, as a countdown shows them. */
function clock(milliseconds: number): string {
  const seconds = Math.max(0, Math.ceil(milliseconds / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** How the desktop's connection to its relay stands, in words. */
function relayWords(text: ReturnType<typeof useUiText>["phoneAccess"]["relay"], status: PhoneLocalStatus): string {
  const host = status.relay.url ? new URL(status.relay.url).host : "";
  switch (status.relay.state) {
    case "connected": return text.connected(host);
    case "connecting": return text.connecting(host);
    // A refusal the relay explained: what to do, not its code.
    case "offline": return status.relay.detail === "relay_claim_required" ? text.claimRequired
      : status.relay.detail === "relay_room_taken" ? text.roomTaken : text.offline(host, status.relay.detail);
    default: return status.enabled ? text.connecting(host) : text.stopped(host);
  }
}

/** A page opened in the user's browser. */
function Page({ href, children }: { href: string; children: string }) {
  return <a href={href} rel="noreferrer" target="_blank">{children}</a>;
}

/**
 * Settings, then Phone: whether paired phones may connect, a pairing code
 * with its QR link, the phones paired, the person's own relay by its address, and Android's notifications. Phones reach this
 * desktop through the relay alone: Tailscale is no longer offered here, though the host still serves an
 * address saved before. Everything here is the desktop host's to keep; this
 * only shows and asks.
 */
export function PhoneAccessPanel() {
  const text = useUiText().phoneAccess;
  const locale = useLocale();
  const ids = useId();
  const [status, setStatus] = useState<PhoneLocalStatus>();
  const [unavailable, setUnavailable] = useState(false);
  const [working, setWorking] = useState(false);
  const [failure, setFailure] = useState<string>();
  const [relayAddress, setRelayAddress] = useState("");
  const [relayClaim, setRelayClaim] = useState("");
  const [relayRefused, setRelayRefused] = useState(false);
  const [port, setPort] = useState("");
  const [code, setCode] = useState<PhonePairingCode>();
  const [now, setNow] = useState(() => Date.now());
  const [paired, setPaired] = useState<string>();
  const [fcmImport, setFcmImport] = useState<PhoneFcmImport>();
  const [removingFcm, setRemovingFcm] = useState(false);
  const pendingFcm = useRef<string | undefined>(undefined);
  const fcmMounted = useRef(true);
  const known = useRef(new Set<string>());

  useEffect(() => {
    let current = true;
    let unlisten: (() => void) | undefined;
    phoneGetStatus().then((next) => {
      if (!current) return;
      setStatus(next);
      setPort(String(next.port));
    }, () => { if (current) setUnavailable(true); });
    void onPhoneStatus((next) => { if (current) setStatus(next); }).then((stop) => {
      if (current) unlisten = stop;
      else stop();
    }, () => undefined);
    return () => {
      current = false;
      unlisten?.();
    };
  }, []);

  // The code is spent once its phone appears among the devices, and void
  // once the gateway stops or its address changes.
  useEffect(() => {
    if (!status) return;
    if (code) {
      const added = status.devices.find((device) => !known.current.has(device.id));
      if (added) {
        setCode(undefined);
        setPaired(added.name);
      } else if (!status.enabled || !status.listening || !status.relay.url) {
        setCode(undefined);
      }
    }
    known.current = new Set(status.devices.map((device) => device.id));
  }, [status, code]);

  useEffect(() => {
    if (!code && !fcmImport) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [code, fcmImport]);

  useEffect(() => {
    fcmMounted.current = true;
    return () => {
      fcmMounted.current = false;
      if (pendingFcm.current) void phoneCancelFcmSender(pendingFcm.current).catch(() => undefined);
    };
  }, []);

  // The relay's pairing link; a code has one whenever the desktop has a relay.
  const link = code?.relayUrl ?? code?.url;
  const matrix = useMemo(() => {
    if (!link) return undefined;
    try {
      return qrCode(link);
    } catch {
      return undefined; // too long for a code here: the words still pair
    }
  }, [link]);

  async function perform<T>(action: () => Promise<T>): Promise<T | undefined> {
    setWorking(true);
    setFailure(undefined);
    try {
      return await action();
    } catch (cause) {
      setFailure(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause)));
      return undefined;
    } finally {
      setWorking(false);
    }
  }

  const configure = (change: Partial<PhoneConfiguration>) => perform(async () => {
    const next = await phoneConfigure(change);
    setStatus(next);
    return next;
  });

  async function setUpRelay() {
    let url: string;
    try { url = relayOrigin(relayAddress); } catch { setRelayRefused(true); return; }
    const next = await perform(() => phoneSetUpRelay(url, relayClaim.trim() || undefined));
    if (next) { setStatus(next); setRelayAddress(""); setRelayClaim(""); }
  }

  /** The deployment key for a relay already set up, which refused its room without one. */
  async function addRelayClaim(url: string) {
    const next = await perform(() => phoneSetUpRelay(url, relayClaim.trim()));
    if (next) { setStatus(next); setRelayClaim(""); }
  }

  async function showCode() {
    if (!status) return;
    known.current = new Set(status.devices.map((device) => device.id));
    setPaired(undefined);
    const next = await perform(phoneCreatePairingCode);
    if (next) {
      setNow(Date.now());
      setCode(next);
    }
  }

  async function chooseFcm() {
    await perform(async () => {
      if (pendingFcm.current) await phoneCancelFcmSender(pendingFcm.current);
      pendingFcm.current = undefined; setFcmImport(undefined); setRemovingFcm(false);
      const preview = await phonePrepareFcmSender();
      if (!fcmMounted.current) { if (preview) await phoneCancelFcmSender(preview.importId); return; }
      if (preview) { pendingFcm.current = preview.importId; setFcmImport(preview); setNow(Date.now()); }
    });
  }
  async function cancelFcm() {
    if (!fcmImport) return;
    const preview = fcmImport;
    await perform(async () => { await phoneCancelFcmSender(preview.importId); pendingFcm.current = undefined; setFcmImport(undefined); });
  }

  const head = (
    <section className="settings-card">
      <p className="settings-explainer">{text.intro}</p>
      {unavailable ? <div className="connection-notice" role="status">{text.unavailable}</div> : <>
        <label className="check-setting"><input checked={status?.enabled ?? false} disabled={!status || working} onChange={(event) => void configure({ enabled: event.target.checked })} type="checkbox" />{text.enable}</label>
        {status?.enabled && status.listening && <p className="settings-explainer">{text.listening(status.port)}</p>}
        {status?.enabled && !status.connected && <p className="settings-explainer">{text.serviceDown}</p>}
      </>}
      {(failure ?? status?.error) && <div className="connection-notice error" role="alert">{failure ?? status?.error}</div>}
    </section>
  );
  if (!status) return head;

  const portNumber = Number(port);
  const portValid = Number.isInteger(portNumber) && portNumber >= 1 && portNumber <= 65535;
  const remaining = code ? code.expiresAtUnixMs - now : 0;
  const dates = new Intl.DateTimeFormat(locale, { dateStyle: "medium" });

  return (
    <>
      {head}
      {/* What is done again and again comes first (the
          code was at the bottom, a scroll away every time): pairing and the
          phones paired, then what is set up once -- the relay, and Android's
          notifications. */}
      <section className="settings-card">
        <h3>{text.pair}</h3>
        {!status.enabled ? <p className="settings-explainer">{text.pairNeedsOn}</p>
          : !status.relay.url ? <p className="settings-explainer">{text.pairNeedsAddress}</p>
          : code ? (
            <div className="phone-access-pairing">
              {matrix && <svg aria-label={text.qr} className="phone-access-qr" role="img" shapeRendering="crispEdges" viewBox={`0 0 ${matrix.length + 8} ${matrix.length + 8}`}>
                <rect fill="#fff" height={matrix.length + 8} width={matrix.length + 8} />
                <path d={qrPath(matrix)} fill="#000" />
              </svg>}
              <div className="phone-access-words">
                <code className="phone-access-code">{code.code.replace(/(.{4})(?=.)/g, "$1-")}</code>
                <p className="settings-explainer">{text.relayCodeHelp}</p>
                <p className={`phone-access-countdown${remaining > 0 ? "" : " expired"}`} role="timer">{remaining > 0 ? text.left(clock(remaining)) : text.expired}</p>
                <div className="settings-actions">
                  <button className="button secondary" disabled={working} onClick={() => void showCode()} type="button">{text.newCode}</button>
                  <button className="button ghost" disabled={working} onClick={() => void perform(async () => { await phoneCancelPairingCode(); setCode(undefined); })} type="button">{text.cancel}</button>
                </div>
              </div>
            </div>
          ) : <>
            {paired && <p className="settings-explainer" role="status">{text.paired(paired)}</p>}
            <div className="settings-actions"><button className="button primary" disabled={working || !status.listening} onClick={() => void showCode()} type="button">{text.showCode}</button></div>
          </>}
      </section>

      <section className="settings-card">
        <h3>{text.devices}</h3>
        {status.devices.length === 0 ? <p className="settings-explainer">{text.noDevices}</p> : (
          <ul className="phone-access-devices">{status.devices.map((device) => (
            <li key={device.id}>
              <span>
                <strong>{device.name}</strong>
                <small>{[
                  text.pairedOn(dates.format(device.createdAtUnixMs)),
                  text.lastSeen(sinceWords(locale, device.lastSeenAtUnixMs)),
                  ...(device.pushSubscribed ? [text.notifications] : []),
                ].join(" · ")}</small>
              </span>
              <button className="button ghost compact" disabled={working} onClick={() => void perform(async () => setStatus(await phoneRevokeDevice(device.id)))} type="button">{text.remove}</button>
            </li>
          ))}</ul>
        )}
        {/* Why no phone is notified, or the last trouble notifying one: the host's own words. */}
        {status.enabled && status.publicOrigin && status.push && !status.push.available && status.push.reason
          && <p className="settings-explainer">{text.pushUnavailable(serviceMessage(locale, status.push.reason))}</p>}
        {status.push?.lastError && <div className="connection-notice" role="status">{text.pushTrouble(serviceMessage(locale, status.push.lastError))}</div>}
      </section>

      <section className="settings-card">
        <h3>{text.relay.title}</h3>
        <p className="settings-explainer">{text.relay.intro}</p>
        {status.relay.url ? <>
          <div className={`connection-notice${status.relay.state === "offline" ? " error" : ""}`} role="status">{relayWords(text.relay, status)}</div>
          {/* A phone the relay turned away for its key: its old app cannot say
              why in the person's words, so this desktop does. */}
          {status.relay.refused && <div className="connection-notice" role="status">{status.relay.refused.reason === "old_app" ? text.relay.oldApp : text.relay.sharedKey}</div>}
          {/* Refused for its deployment key: it is entered here, for the relay
              already set up, not only by removing it and setting it up again. */}
          {status.relay.state === "offline" && status.relay.detail === "relay_claim_required" && <div className="phone-access-address">
            <label htmlFor={`${ids}-relay-claim`}>{text.relay.claim}</label>
            <span className="phone-access-inline">
              <input autoComplete="off" disabled={!status.relay.available} id={`${ids}-relay-claim`} onChange={(event) => setRelayClaim(event.target.value)}
                onKeyDown={(event) => { if (event.key === "Enter" && relayClaim.trim()) void addRelayClaim(status.relay.url!); }} spellCheck={false} type="password" value={relayClaim} />
              <button className="button secondary compact" disabled={working || !relayClaim.trim() || !status.relay.available} onClick={() => void addRelayClaim(status.relay.url!)} type="button">{text.relay.connect}</button>
            </span>
          </div>}
          <div className="settings-actions">
            <button className="button ghost compact" disabled={working} onClick={() => void perform(async () => setStatus(await phoneRemoveRelay()))} type="button">{text.relay.remove}</button>
          </div>
          <small className="phone-access-reason">{text.relay.removeHelp}</small>
        </> : <div className="phone-access-address">
          <label htmlFor={`${ids}-relay`}>{text.relay.address}</label>
          <span className="phone-access-inline">
            <input
              aria-describedby={`${ids}-relay-help`}
              disabled={!status.relay.available}
              id={`${ids}-relay`}
              onChange={(event) => { setRelayAddress(event.target.value); setRelayRefused(false); }}
              onKeyDown={(event) => { if (event.key === "Enter") void setUpRelay(); }}
              placeholder={RELAY_EXAMPLE}
              spellCheck={false}
              value={relayAddress}
            />
            <button className="button secondary compact" disabled={working || !relayAddress.trim() || !status.relay.available} onClick={() => void setUpRelay()} type="button">{text.relay.connect}</button>
          </span>
          <small className={relayRefused ? "phone-access-refused" : undefined} id={`${ids}-relay-help`} role={relayRefused ? "alert" : undefined}>{relayRefused ? text.relay.invalid : text.relay.addressHelp}</small>
          <label htmlFor={`${ids}-relay-claim`}>{text.relay.claim}</label>
          <span className="phone-access-inline">
            <input
              aria-describedby={`${ids}-relay-claim-help`}
              autoComplete="off"
              disabled={!status.relay.available}
              id={`${ids}-relay-claim`}
              onChange={(event) => setRelayClaim(event.target.value)}
              onKeyDown={(event) => { if (event.key === "Enter") void setUpRelay(); }}
              spellCheck={false}
              type="password"
              value={relayClaim}
            />
          </span>
          <small id={`${ids}-relay-claim-help`}>{text.relay.claimHelp}</small>
        </div>}
        {!status.relay.available && status.relay.reason && <small className="phone-access-reason">{serviceMessage(locale, status.relay.reason)}</small>}
        <details className="phone-access-port">
          <summary>{text.port}: {status.port}</summary>
          <span className="phone-access-inline">
            <input aria-label={text.port} inputMode="numeric" max={65535} min={1} onChange={(event) => setPort(event.target.value)} type="number" value={port} />
            <button className="button secondary compact" disabled={working || !portValid || portNumber === status.port} onClick={() => void configure({ port: portNumber })} type="button">{text.save}</button>
          </span>
          <small>{text.portHelp}</small>
        </details>
      </section>

      {status.nativePushSetup && <section className="settings-card">
        <h3>{text.firebase.title}</h3>
        <p className="settings-explainer">{text.firebase.intro}</p>
        <p className="settings-explainer">{status.nativePush?.configured && status.nativePush.projectId
          ? text.firebase.configured(status.nativePush.projectId) : text.firebase.notConfigured}</p>
        {status.nativePushSetup.reason && <div className="connection-notice" role="status">{serviceMessage(locale, status.nativePushSetup.reason)}</div>}
        {status.nativePush?.configured && !status.nativePush.available && status.nativePush.reason
          && <p className="settings-explainer">{serviceMessage(locale, status.nativePush.reason)}</p>}
        {status.nativePush?.lastError && <div className="connection-notice" role="status">{text.pushTrouble(serviceMessage(locale, status.nativePush.lastError))}</div>}
        <details className="phone-access-port">
          <summary>{text.firebase.help}</summary>
          <p className="settings-explainer">{text.firebase.fileHelp}<InfoTip>{text.firebase.fileHelpMore}</InfoTip></p>
          <Page href="https://console.firebase.google.com/">{text.firebase.console}</Page>
          <p className="settings-explainer">{text.firebase.privacy}</p>
        </details>
        {fcmImport ? <div className="phone-access-setup" role="status">
          <p>{text.firebase.review(fcmImport.projectId)}</p>
          {fcmImport.replacing && <p className="settings-explainer">{text.firebase.replacing}</p>}
          {now >= fcmImport.expiresAtUnixMs && <p className="settings-explainer">{text.firebase.expired}</p>}
          <div className="settings-actions">
            <button className="button primary" disabled={working || now >= fcmImport.expiresAtUnixMs} type="button" onClick={() => void perform(async () => {
              const next = await phoneConfirmFcmSender(fcmImport.importId);
              setStatus(next); pendingFcm.current = undefined; setFcmImport(undefined);
            })}>{text.firebase.confirm}</button>
            <button className="button ghost" disabled={working} onClick={() => void cancelFcm()} type="button">{text.cancel}</button>
          </div>
        </div> : removingFcm ? <div className="phone-access-setup" role="status">
          <p>{text.firebase.removing}</p>
          <div className="settings-actions">
            <button className="button secondary" disabled={working} type="button" onClick={() => void perform(async () => {
              setStatus(await phoneRemoveFcmSender()); setRemovingFcm(false);
            })}>{text.firebase.removeConfirm}</button>
            <button className="button ghost" disabled={working} onClick={() => setRemovingFcm(false)} type="button">{text.cancel}</button>
          </div>
        </div> : <div className="settings-actions">
          <button className="button secondary" disabled={working || !status.nativePushSetup.available} onClick={() => void chooseFcm()} type="button">{text.firebase.choose}</button>
          {(status.nativePushSetup.stored || !status.nativePushSetup.available) && <button className="button ghost" disabled={working} onClick={() => setRemovingFcm(true)} type="button">{status.nativePushSetup.available ? text.firebase.remove : text.firebase.reset}</button>}
        </div>}
      </section>}
    </>
  );
}
