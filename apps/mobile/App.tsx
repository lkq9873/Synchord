import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { Image, ScrollView, useColorScheme, View } from "react-native";
import { SafeAreaProvider, useSafeAreaInsets } from "react-native-safe-area-context";
import { StatusBar } from "expo-status-bar";
import { isRunningInExpoGo } from "expo";
import { randomUUID } from "expo-crypto";
import type { Locale } from "../desktop/src/i18n";
import { Gateway, GatewayError } from "../../packages/phone-client/gateway";
import icon from "../desktop/phone/public/icons/icon-192.png";
import launchMark from "./assets/splash-mark.png";
import { connectDesktop, upgradeRelayKey, type NativePairing } from "./src/client/pairing";
import { desktopWay } from "./src/client/transport";
import { pairingStore } from "./src/client/secureStore";
import { localeStore } from "./src/client/localeStore";
import { ShareInbox } from "./src/client/shares";
import { createShareStore } from "./src/client/shareStore";
import { forgetShareIntake, useShareIntake } from "./src/client/useShareIntake";
import { PickerRecovery } from "./src/client/pickerRecovery";
import { createPickerStore } from "./src/client/pickerStore";
import { PickerRecoveryContext, usePickerResume } from "./src/client/usePickerRecovery";
import { ComposerJournal } from "./src/client/composerJournal";
import { createComposerStore } from "./src/client/composerStore";
import { ComposerJournalContext } from "./src/client/useComposerJournal";
import { TaskShelf } from "./src/client/taskShelf";
import { createTaskShelfStore } from "./src/client/taskShelfStore";
import { TaskShelfContext } from "./src/client/useTaskShelf";
import { createNativeNotifications } from "./src/client/expoNotifications";
import { NativeNotificationsContext, useNativeNotificationLifecycle } from "./src/client/useNativeNotifications";
import { Button, Confirm, Spinner, T } from "./src/ui/kit";
import { PairingScreen } from "./src/ui/PairingScreen";
import { RecoveryWaiting } from "./src/ui/PickerRecovery";
import { ShareWaiting } from "./src/ui/SharedContent";
import { Note } from "./src/ui/shell";
import { Language, STRINGS, systemLocale, useStrings } from "./src/ui/strings";
import { ThemeContext, themeFor } from "./src/ui/theme";
import { ConnectedWorkbench } from "./src/ui/Workbench";

export default function App() {
  const theme = themeFor(useColorScheme());
  const [locale, setLocaleState] = useState<Locale>(systemLocale), chosen = useRef(false);
  useEffect(() => { void localeStore.load().then((saved) => { if (saved && !chosen.current) setLocaleState(saved); }); }, []);
  const setLocale = useCallback((value: Locale) => { chosen.current = true; setLocaleState(value); void localeStore.save(value); }, []);
  return (
    <SafeAreaProvider>
      <ThemeContext.Provider value={theme}>
        <Language.Provider value={locale}>
          <StatusBar style={theme.dark ? "light" : "dark"} />
          <Root background={theme.colors.bg}>
            {isRunningInExpoGo() ? <Centered><T tone="text2" style={{ textAlign: "center" }}>{STRINGS[locale].app.expoGo}</T></Centered>
              : <NativeApp locale={locale} setLocale={setLocale} />}
          </Root>
        </Language.Provider>
      </ThemeContext.Provider>
    </SafeAreaProvider>
  );
}

/**
 * Android draws the app edge to edge: the status bar is transparent over it.
 * The top inset is kept here, once, so nothing scrolls underneath the clock.
 */
function Root({ background, children }: { background: string; children: ReactNode }) {
  const insets = useSafeAreaInsets();
  return <View style={{ flex: 1, paddingTop: insets.top, backgroundColor: background }}>{children}</View>;
}

/**
 * While the pairing is read: the launch screen's mark where it was, and only
 * if the read takes a while, that it is being read -- a spinner shown at once
 * flashed between the launch screen and the app.
 */
function Launching({ label }: { label: string }) {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setSlow(true), 1200);
    return () => clearTimeout(timer);
  }, []);
  return (
    <View style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 28 }}>
      <Image source={launchMark} style={{ width: 72, height: 96 }} accessibilityIgnoresInvertColors />
      {slow && <Spinner size="small" label={label} />}
    </View>
  );
}

/** A screen with one thing in the middle: loading, a problem, a connection. */
function Centered({ children }: { children: ReactNode }) {
  const insets = useSafeAreaInsets();
  return (
    <ScrollView contentContainerStyle={{ flexGrow: 1, justifyContent: "center", paddingHorizontal: 28, paddingTop: 24, paddingBottom: insets.bottom + 24, gap: 16 }}>
      {children}
    </ScrollView>
  );
}

function NativeApp({ locale, setLocale }: { locale: Locale; setLocale(value: Locale): void }) {
  const strings = useStrings();
  const recovery = useMemo(() => new PickerRecovery(createPickerStore(), async () => (await import("./src/client/photos")).recoverPhoto(), randomUUID), []);
  const composers = useMemo(() => new ComposerJournal(createComposerStore()), []);
  const taskShelf = useMemo(() => new TaskShelf(createTaskShelfStore()), []);
  useEffect(() => { void taskShelf.initialize(); }, [taskShelf]);
  usePickerResume(recovery);
  const [device, setDevice] = useState<NativePairing>();
  const notifications = useMemo(createNativeNotifications, []);
  useEffect(() => { notifications.setLocale(locale); }, [notifications, locale]);
  useNativeNotificationLifecycle(notifications, device);
  const shares = useMemo(() => new ShareInbox(undefined, { store: createShareStore(), uuid: randomUUID }), []);
  const shareView = useSyncExternalStore(shares.subscribe, shares.snapshot, shares.snapshot);
  const [loading, setLoading] = useState(true);
  const [forgetting, setForgetting] = useState(false), forgetTask = useRef<Promise<void> | undefined>(undefined);
  const [problem, setProblem] = useState<"unreadable" | "forget">();
  const [revoked, setRevoked] = useState(false);
  useEffect(() => { void shares.initialize(); }, [shares]);
  // A cold share must not become unowned while secure pairing is still loading.
  useShareIntake(shares, device, !loading && !forgetting && !problem && shares.available());
  const load = useCallback(async () => {
    setLoading(true); setProblem(undefined);
    try { setDevice(await pairingStore.load()); }
    catch { setProblem("unreadable"); }
    finally { setLoading(false); }
  }, []);
  useEffect(() => { void load(); }, [load]);
  const forget = useCallback(() => {
    if (forgetTask.current) return forgetTask.current;
    setForgetting(true);
    return forgetTask.current = (async () => {
      try {
        await notifications.forget(); await forgetShareIntake(shares); await composers.forget(); await recovery.discard(); await pairingStore.forget();
        setDevice(undefined); setRevoked(false); setProblem(undefined);
      } catch { setProblem("forget"); }
      finally { setForgetting(false); }
    })().finally(() => { forgetTask.current = undefined; });
  }, []);
  const onRevoked = useCallback(() => setRevoked(true), []);

  let screen: ReactNode;
  if (loading) screen = <Launching label={strings.app.readingPairing} />;
  else if (problem) screen = (
    <Centered>
      <Note icon="alert" tone="danger">{problem === "forget" ? strings.app.forgetFailed : strings.app.pairingUnreadable}</Note>
      <Button variant="primary" label={strings.common.retry} onPress={() => problem === "forget" ? void forget() : void load()} />
      <Button variant="text" label={strings.settings.forget} onPress={() => void forget()} />
    </Centered>
  );
  else if (device && revoked) screen = (
    <Centered>
      <Image source={icon} style={{ width: 56, height: 56, borderRadius: 14, alignSelf: "center" }} />
      <T variant="title" style={{ textAlign: "center" }}>{strings.app.revokedTitle}</T>
      <T tone="text2" style={{ textAlign: "center" }}>{strings.app.revokedBody}</T>
      <Button variant="primary" label={strings.app.pairAgain} busy={forgetting} disabled={forgetting} onPress={() => void forget()} />
    </Centered>
  );
  else if (device) screen = <Paired {...{ device, shares, forget, locale, setLocale, onRevoked, onKeyed: setDevice }} />;
  else screen = <PairingScreen onPaired={setDevice} setLocale={setLocale}
    banner={(shareView.entries.length || shareView.notice || shareView.problem) ? <View style={{ gap: 8 }}><ShareWaiting inbox={shares} view={shareView} /><RecoveryWaiting /></View> : <RecoveryWaiting />} />;

  return (
    <NativeNotificationsContext.Provider value={notifications}>
      <ComposerJournalContext.Provider value={composers}>
        <PickerRecoveryContext.Provider value={recovery}>
          <TaskShelfContext.Provider value={taskShelf}>
            {screen}
          </TaskShelfContext.Provider>
        </PickerRecoveryContext.Provider>
      </ComposerJournalContext.Provider>
    </NativeNotificationsContext.Provider>
  );
}

function Paired({ device, shares, forget, locale, setLocale, onRevoked, onKeyed }: {
  device: NativePairing; shares: ShareInbox; forget(): Promise<void>; locale: Locale; setLocale(value: Locale): void; onRevoked(): void;
  /** A phone paired through the relay before phones had keys of their own fetched its own: it connects again with it. */
  onKeyed(device: NativePairing): void;
}) {
  const strings = useStrings();
  const [gateway, setGateway] = useState<Gateway>();
  const [error, setError] = useState("");
  const [connecting, setConnecting] = useState(false);
  const [retry, setRetry] = useState(0);
  const [confirm, setConfirm] = useState(false);
  const shareView = useSyncExternalStore(shares.subscribe, shares.snapshot, shares.snapshot);
  // One way per pairing: Tailscale's address, or one relay link that its gateway client and event socket share.
  const way = useMemo(() => desktopWay(device), [device]);
  useEffect(() => () => way.close(), [way]);
  useEffect(() => {
    let active = true;
    setConnecting(true); setError(""); setGateway(undefined);
    void connectDesktop(device, way.request, randomUUID).then(async ({ gateway: next }) => {
      // Its own relay key, once the desktop is known to be its own.
      const keyed = await upgradeRelayKey(device, way.request);
      if (keyed) { await pairingStore.save(keyed); if (active) onKeyed(keyed); return; }
      if (active) setGateway(next);
    }).catch((cause) => {
      if (!active) return;
      if (cause instanceof GatewayError && cause.unauthorized) onRevoked();
      else setError(cause instanceof Error ? cause.message : strings.app.connectFailed);
    }).finally(() => { if (active) setConnecting(false); });
    return () => { active = false; };
  }, [device, way, retry, onRevoked, onKeyed]);
  if (gateway) return <ConnectedWorkbench {...{ device, gateway, way, shares, forget, locale, setLocale, onRevoked }} />;
  return (
    <Centered>
      <Image source={icon} style={{ width: 56, height: 56, borderRadius: 14, alignSelf: "center" }} />
      <View style={{ gap: 4 }}>
        <T variant="title" style={{ textAlign: "center" }}>Synchord</T>
        <T variant="small" tone="muted" style={{ textAlign: "center" }}>{new URL(device.origin).hostname}</T>
      </View>
      <ShareWaiting inbox={shares} view={shareView} />
      <RecoveryWaiting />
      {connecting && <View style={{ alignItems: "center", gap: 8 }}><Spinner label={strings.connection.connecting} /><T variant="small" tone="muted">{strings.connection.connecting}</T></View>}
      {!!error && <Note icon="wifiOff" tone="danger">{error}</Note>}
      <Button variant="primary" icon="refresh" label={strings.connection.reconnect} disabled={connecting} onPress={() => setRetry((value) => value + 1)} />
      <Button variant="text" label={strings.settings.forget} onPress={() => setConfirm(true)} />
      <Confirm visible={confirm} title={strings.settings.forgetTitle} body={strings.settings.forgetBody} confirmLabel={strings.settings.forget}
        cancelLabel={strings.common.cancel} danger onCancel={() => setConfirm(false)} onConfirm={() => { setConfirm(false); void forget(); }} />
    </Centered>
  );
}
