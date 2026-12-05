import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { PhoneBootstrap, PhonePending, PhoneState } from "../phoneContract";
import { useUiText } from "../locale";
import { setCurrentGateway } from "./current";
import type { SessionFeed } from "./feed";
import { Gateway, GatewayError, indexedDeviceStore, type DeviceStore, type StoredDevice } from "./gateway";
import { watchKeyboard } from "./keyboard";
import { NewConversation } from "./NewConversation";
import { forgetNotifications } from "./notifications";
import { PairingScreen, takePairingCode } from "./PairingScreen";
import type { PhoneLanguage } from "./phoneLocale";
import { PhoneSettings } from "./PhoneSettings";
import { SessionList } from "./SessionList";
import { SessionScreen } from "./SessionScreen";
import { PhoneSocket, type SocketStatus } from "./socket";

/** What the phone shows: the list, or one conversation (`#session=<id>`). */
function routeFromHash(hash: string): string | undefined {
  const match = /^#session=(.+)$/.exec(hash);
  if (!match) return undefined;
  try {
    return decodeURIComponent(match[1]);
  } catch {
    return undefined;
  }
}

function useHashRoute(): [string | undefined, (sessionId?: string) => void] {
  const [sessionId, setSessionId] = useState(() => routeFromHash(location.hash));
  useEffect(() => {
    const changed = () => setSessionId(routeFromHash(location.hash));
    addEventListener("hashchange", changed);
    return () => removeEventListener("hashchange", changed);
  }, []);
  const go = useCallback((next?: string) => {
    location.hash = next ? `session=${encodeURIComponent(next)}` : "";
  }, []);
  return [sessionId, go];
}

/**
 * Synchord on the phone: pair once with a code from the desktop, then the
 * conversations of all five Agents as the computer has them, live. The token
 * stays in the phone's own storage; everything else comes from the computer
 * each time and is never taken as still true after a reconnect.
 */
export function PhoneApp({ store = indexedDeviceStore, language = "auto", onLanguage = () => undefined }: {
  store?: DeviceStore;
  /** The language chosen on the phone, and how to choose another. */
  language?: PhoneLanguage;
  onLanguage?: (language: PhoneLanguage) => void;
}) {
  const [device, setDevice] = useState<StoredDevice | null>();
  const [notice, setNotice] = useState<string>();
  // A pairing link's code leaves the address at once, paired or not: a Home
  // Screen icon keeps the code it was added with in its start page.
  const [carried, setCarried] = useState(takePairingCode);
  useEffect(() => {
    store.load().then((stored) => {
      setDevice(stored ?? null);
      // Paired already: the code the icon still carries is spent.
      if (stored) setCarried(undefined);
    }, () => setDevice(null));
  }, [store]);
  useEffect(() => watchKeyboard(), []);
  const forget = useCallback(async (why?: string) => {
    try { await store.forget(); } catch { /* nothing kept to forget */ }
    setNotice(why);
    setDevice(null);
  }, [store]);
  if (device === undefined) return <div className="phone-app phone-splash" aria-busy="true" />;
  if (!device) {
    return <div className="phone-app"><StatusCover /><PairingScreen carried={carried} language={language} notice={notice} onLanguage={onLanguage} onPaired={async (paired) => {
      await store.save(paired);
      setNotice(undefined);
      setCarried(undefined);
      setDevice(paired);
    }} /></div>;
  }
  return <PairedPhone device={device} language={language} onForget={forget} onLanguage={onLanguage} />;
}

/**
 * iOS 26 blurs the top of a Home Screen app drawn under its status bar
 * (Liquid Glass's edge effect), and the blur reached the header's title. The
 * page now asks for an opaque status bar (index.html); an icon added before
 * may still draw under it, and WebKit leaves the blur out when a fixed box
 * with a colour covers the top edge -- so this one does, as tall as the
 * status bar, which is nothing at all under an opaque one.
 */
function StatusCover() {
  return <div aria-hidden="true" className="phone-status-cover" />;
}

function PairedPhone({ device, language, onForget, onLanguage }: {
  device: StoredDevice;
  language: PhoneLanguage;
  onForget: (why?: string) => Promise<void>;
  onLanguage: (language: PhoneLanguage) => void;
}) {
  const text = useUiText().phone;
  const gateway = useMemo(() => new Gateway(device.token), [device.token]);
  const [bootstrap, setBootstrap] = useState<PhoneBootstrap>();
  const [status, setStatus] = useState<SocketStatus>("connecting");
  const [state, setState] = useState<PhoneState>();
  const [pending, setPending] = useState<PhonePending[]>([]);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const [sessionId, open] = useHashRoute();
  const feeds = useRef(new Set<SessionFeed>());
  const revoked = useRef(false);

  const socket = useMemo(() => new PhoneSocket(gateway, {
    status: (next) => {
      setStatus(next);
      if (next === "open") for (const feed of feeds.current) void feed.sync();
      else for (const feed of feeds.current) feed.disconnected();
      if (next === "revoked" && !revoked.current) {
        revoked.current = true;
        void onForget(text.status.revoked);
      }
    },
    state: (next) => {
      setState(next);
      setPending(next.pending);
    },
    event: (event) => {
      for (const feed of feeds.current) feed.receive(event);
    },
    request: (request) => setPending((current) => current.some((item) => item.requestId === request.requestId) ? current : [...current, request]),
    dismiss: (requestId) => {
      setPending((current) => current.filter((item) => item.requestId !== requestId));
      dismissNotifications(requestId);
    },
  }), [gateway, onForget, text.status.revoked]);

  useEffect(() => {
    setCurrentGateway(gateway);
    socket.start();
    const wake = () => { if (document.visibilityState === "visible") socket.wake(); };
    document.addEventListener("visibilitychange", wake);
    return () => {
      document.removeEventListener("visibilitychange", wake);
      socket.stop();
      setCurrentGateway(undefined);
    };
  }, [gateway, socket]);

  // The features and the service's state, read again on each connection (a
  // Synchord updated meanwhile may offer more) and when the settings ask.
  const shown = useRef(true);
  useEffect(() => {
    shown.current = true;
    return () => { shown.current = false; };
  }, []);
  const readBootstrap = useCallback(() => {
    gateway.bootstrap().then((next) => { if (shown.current) setBootstrap(next); }, (error) => {
      if (shown.current && error instanceof GatewayError && error.unauthorized && !revoked.current) {
        revoked.current = true;
        void onForget(text.status.revoked);
      }
    });
  }, [gateway, onForget, text.status.revoked]);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- read on connecting, not on every reading
  useEffect(() => {
    if (status === "open" || !bootstrap) readBootstrap();
  }, [gateway, status]);

  const features = bootstrap?.features ?? [];
  const service = state?.service ?? bootstrap?.service;
  const operations = features.includes("operations") && Boolean(service?.connected);
  const connection = status === "open" && service && !service.connected ? text.status.serviceDown
    : status === "open" ? undefined
    : status === "incompatible" ? text.status.incompatible
    : status === "reconnecting" ? text.status.reconnecting
    : status === "stopped" ? text.status.stopped
    : text.status.connecting;

  return (
    <div className="phone-app">
      <StatusCover />
      {sessionId ? (
        <SessionScreen
          key={sessionId}
          sessionId={sessionId}
          gateway={gateway}
          socket={socket}
          feeds={feeds.current}
          state={state}
          pending={pending.filter((item) => item.request.sessionId === sessionId)}
          operations={operations}
          connection={connection}
          onBack={() => open(undefined)}
        />
      ) : (
        <SessionList
          state={state}
          pending={pending}
          connection={connection}
          workflows={features.includes("workflows") ? { gateway, operations } : undefined}
          onOpen={open}
          onSettings={() => setSettingsOpen(true)}
          onNew={operations && state?.catalog ? () => setCreating(true) : undefined}
        />
      )}
      {creating && state?.catalog && <NewConversation
        catalog={state.catalog}
        gateway={gateway}
        onClose={() => setCreating(false)}
        onCreated={(created) => { setCreating(false); open(created); }}
      />}
      {settingsOpen && <PhoneSettings
        device={device}
        gateway={gateway}
        bootstrap={bootstrap}
        language={language}
        onLanguage={onLanguage}
        onRefresh={readBootstrap}
        onClose={() => setSettingsOpen(false)}
        // The computer stops notifying it first, while this phone can still ask.
        onForget={() => void forgetNotifications(gateway).then(() => onForget())}
      />}
    </div>
  );
}

/** A request answered or withdrawn: its notification goes too, where shown. */
function dismissNotifications(requestId: string): void {
  const worker = navigator.serviceWorker?.controller;
  worker?.postMessage({ type: "dismiss", tags: [`synchord:approval:${requestId}`, `synchord:input:${requestId}`] });
}
