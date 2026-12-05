import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Image, Platform, ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { Locale } from "../../../desktop/src/i18n";
import { groupPairingCode, normalizePairingCode } from "../../../../packages/phone-client/gateway";
import { desktopLink, OwnKeyUnavailable, pairDesktop, pairThroughRelay, type LinkedRelayRoute, type NativePairing } from "../client/pairing";
import { expoRelayCrypto } from "../client/relayCrypto";
import { pairingStore } from "../client/secureStore";
import icon from "../../../desktop/phone/public/icons/icon-192.png";
import { Button, Field, Input, Segmented, T } from "./kit";
import { PairingScanner } from "./PairingScanner";
import { Note } from "./shell";
import { LOCALES, useLocale, useStrings } from "./strings";
import { KeyboardSafe } from "./KeyboardSafe";
import { useTheme } from "./theme";

export function PairingScreen({ onPaired, setLocale, banner }: { onPaired: (device: NativePairing) => void; setLocale?(value: Locale): void; banner?: ReactNode }) {
  const strings = useStrings(), locale = useLocale(), { colors, font } = useTheme(), insets = useSafeAreaInsets();
  const owner = useRef({ live: true, busy: false });
  useLayoutEffect(() => { owner.current.live = true; return () => { owner.current.live = false; }; }, []);
  const [scanning, setScanning] = useState(false);
  const [origin, setOrigin] = useState("");
  const [code, setCode] = useState("");
  // The relay's room and key, from a relay's QR code or pasted link; a typed address is Tailscale's.
  const [relay, setRelay] = useState<LinkedRelayRoute>();
  const take = (link: ReturnType<typeof desktopLink>) => { setOrigin(link.origin); setCode(groupPairingCode(link.code)); setRelay(link.relay); setError(""); };
  // The phone's own model name ("SM-S931Q", "MI 8 Explorer Edition") tells devices apart on the desktop.
  const [name, setName] = useState(() => String((Platform.constants as { Model?: unknown } | undefined)?.Model ?? "").trim().slice(0, 80) || "Android phone");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    if (!owner.current.live || owner.current.busy) return;
    owner.current.busy = true; setBusy(true); setError("");
    try {
      const device = relay ? await pairThroughRelay({ relay: origin, room: relay.room, key: relay.key, code: normalizePairingCode(code), ...(relay.shared ? { shared: true as const } : {}) }, name, expoRelayCrypto())
        : await pairDesktop(origin, code, name, (input, init) => fetch(input, init));
      if (!owner.current.live) return;
      await pairingStore.save(device);
      if (owner.current.live) onPaired(device);
    } catch (cause) {
      if (!owner.current.live) return;
      // Paired without a key of its own: nothing kept, said in the person's words.
      if (cause instanceof OwnKeyUnavailable) setError(cause.old ? strings.pairing.ownKeyOld : strings.pairing.ownKeyFailed(cause.detail));
      else setError(cause instanceof Error ? cause.message : strings.app.connectFailed);
    }
    finally { owner.current.busy = false; if (owner.current.live) setBusy(false); }
  };
  return (
    <>
      <PairingScanner visible={scanning} onCancel={() => setScanning(false)} onLink={(link) => {
        if (!owner.current.live || owner.current.busy) return;
        setScanning(false); take(link);
      }} />
      <KeyboardSafe>
        <ScrollView contentContainerStyle={{ paddingTop: 36, paddingBottom: insets.bottom + 24, paddingHorizontal: 24, gap: 18 }} keyboardShouldPersistTaps="handled">
          {banner}
          <Image source={icon} accessibilityIgnoresInvertColors style={{ width: 60, height: 60, borderRadius: 15 }} />
          <View style={{ gap: 8 }}>
            <T variant="display">{strings.pairing.title}</T>
            <T tone="text2">{strings.pairing.intro}</T>
          </View>
          <Button icon="qr" label={strings.pairing.scan} disabled={busy} onPress={() => setScanning(true)} />
          <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
            <View style={{ flex: 1, height: 1, backgroundColor: colors.line }} />
            <T variant="caption" tone="muted">{strings.pairing.manual}</T>
            <View style={{ flex: 1, height: 1, backgroundColor: colors.line }} />
          </View>
          <Field label={strings.pairing.address}>
            <Input accessibilityLabel={strings.pairing.addressLabel} value={origin} autoCorrect={false} autoCapitalize="none" keyboardType="url" editable={!busy}
              placeholder="https://computer.tailnet.ts.net" onChangeText={(value) => {
                if (value.includes("#pair=") || value.includes("&pair=")) {
                  try { take(desktopLink(value)); }
                  catch (cause) { setOrigin(""); setCode(""); setRelay(undefined); setError(cause instanceof Error ? cause.message : strings.app.connectFailed); }
                } else { setOrigin(value); setRelay(undefined); }
              }} />
          </Field>
          {relay && <T variant="small" tone="muted">{strings.pairing.viaRelay}</T>}
          <Field label={strings.pairing.code}>
            <Input accessibilityLabel={strings.pairing.code} value={code} autoCorrect={false} autoCapitalize="characters" editable={!busy} placeholder="XXXX-XXXX-XXXX"
              onChangeText={(value) => setCode(groupPairingCode(value))} style={{ fontFamily: font.mono, letterSpacing: 1.5 }} />
          </Field>
          <Field label={strings.pairing.name}>
            <Input accessibilityLabel={strings.pairing.name} value={name} onChangeText={setName} maxLength={80} editable={!busy} />
          </Field>
          {!!error && <Note icon="alert" tone="danger">{error}</Note>}
          <Button variant="primary" label={busy ? strings.pairing.pairing : strings.pairing.pair} accessibilityLabel={strings.pairing.pair} busy={busy}
            disabled={busy || !origin || code.length < 12 || !name.trim()} onPress={() => void submit()} />
          {setLocale && (
            <View style={{ alignItems: "center", gap: 8, paddingTop: 8 }}>
              <Segmented label={strings.pairing.language} value={locale} onChange={setLocale} options={LOCALES} />
            </View>
          )}
        </ScrollView>
      </KeyboardSafe>
    </>
  );
}
