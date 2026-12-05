import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ActivityIndicator, AppState, Linking, Modal, Pressable, Text, View } from "react-native";
import { SafeAreaProvider, useSafeAreaInsets } from "react-native-safe-area-context";
import { Camera, CameraView, type BarcodeScanningResult } from "expo-camera";
import type { PermissionResponse } from "expo";
import { desktopLink } from "../client/pairing";
import { Icon } from "./icons";
import { Button } from "./kit";
import { useStrings } from "./strings";
import { type } from "./theme";

type DesktopLink = ReturnType<typeof desktopLink>;
type Props = { visible: boolean; onCancel(): void; onLink(link: DesktopLink): void };
export function PairingScanner({ visible, ...props }: Props) {
  return visible ? <Scanner {...props} /> : null;
}

const WHITE = "#ffffff", DIM = "rgba(255, 255, 255, 0.75)";

function Scanner({ onCancel, onLink }: Omit<Props, "visible">) {
  const strings = useStrings().scanner, initial = AppState.currentState === "active";
  const owner = useRef({ live: true, foreground: initial, generation: 0, query: 0, taken: false, requesting: false });
  const [foreground, setForeground] = useState(initial), [permission, setPermission] = useState<PermissionResponse>();
  const [requesting, setRequesting] = useState(false), [error, setError] = useState<string>();
  const readPermission = async () => {
    const current = owner.current, query = ++current.query;
    try {
      const next = await Camera.getCameraPermissionsAsync();
      if (current.live && current.foreground && current.query === query) setPermission(next);
    } catch {
      if (current.live && current.foreground && current.query === query) setError(strings.permissionUnreadable);
    }
  };
  useLayoutEffect(() => {
    const current = owner.current; current.live = true;
    if (current.foreground) void readPermission();
    const listener = AppState.addEventListener("change", (state) => {
      const active = state === "active";
      if (current.foreground === active) return;
      current.foreground = active; current.generation += 1; current.query += 1;
      setForeground(active); setPermission(undefined);
      if (active) void readPermission();
    });
    return () => { current.live = false; current.generation += 1; current.query += 1; listener.remove(); };
  }, []);
  const generation = owner.current.generation;
  const ownsFrame = () => owner.current.live && owner.current.foreground && owner.current.generation === generation && !owner.current.taken;
  const close = () => { owner.current.live = false; owner.current.generation += 1; onCancel(); };
  const scan = (frame: BarcodeScanningResult) => {
    if (!ownsFrame() || !permission?.granted) return;
    // Mark taken before calling the parent: queued frames cannot change the
    // chosen desktop or pair twice, even before React commits the dismissal.
    owner.current.taken = true;
    try {
      if (frame.type !== "qr" || typeof frame.data !== "string" || frame.data.length > 4096) throw new Error("Invalid QR");
      onLink(desktopLink(frame.data));
    } catch {
      setError(strings.notPairing);
    }
  };
  const requestPermission = async () => {
    const current = owner.current;
    if (!current.live || !current.foreground || current.requesting) return;
    current.requesting = true; current.query += 1; setRequesting(true); setError(undefined);
    try { await Camera.requestCameraPermissionsAsync(); }
    catch { if (current.live) setError(strings.permissionFailed); }
    finally {
      current.requesting = false;
      if (current.live) { setRequesting(false); if (current.foreground) void readPermission(); }
    }
  };
  const again = () => { owner.current.taken = false; owner.current.generation += 1; setError(undefined); if (!permission) void readPermission(); };
  const camera = !!foreground && !error && !!permission?.granted;
  return (
    <Modal visible animationType="slide" statusBarTranslucent navigationBarTranslucent onRequestClose={close}>
      <SafeAreaProvider>
        <View style={{ flex: 1, backgroundColor: "#000000" }}>
          {camera && <CameraView key={generation} accessibilityLabel={strings.camera} style={{ position: "absolute", top: 0, right: 0, bottom: 0, left: 0 }} facing="back" mode="picture" mute
            barcodeScannerSettings={{ barcodeTypes: ["qr"] }} onBarcodeScanned={scan}
            onMountError={() => { if (ownsFrame()) { owner.current.taken = true; setError(strings.cameraFailed); } }} />}
          <Overlay {...{ close, strings }} camera={camera}>
            {!foreground ? <Message>{strings.paused}</Message>
              : error ? <View style={{ gap: 14, alignItems: "center" }}><Message>{error}</Message><Button variant="primary" icon="refresh" label={strings.again} onPress={again} /></View>
                : !permission ? <ActivityIndicator accessibilityLabel={strings.checking} color={WHITE} />
                  : !permission.granted ? (
                    <View style={{ gap: 14, alignItems: "center" }}>
                      <Icon name="camera" size={34} color={WHITE} />
                      <Message>{strings.why}</Message>
                      {permission.canAskAgain
                        ? <Button variant="primary" label={strings.allow} disabled={requesting} onPress={() => { void requestPermission(); }} />
                        : <Button variant="primary" label={strings.openSettings} onPress={() => { void Linking.openSettings().catch(() => { if (owner.current.live) setError(strings.settingsFailed); }); }} />}
                    </View>
                  ) : null}
          </Overlay>
        </View>
      </SafeAreaProvider>
    </Modal>
  );
}

function Message({ children }: { children: string }) {
  return <Text style={[type.body, { color: WHITE, textAlign: "center" }]}>{children}</Text>;
}

/** The frame to aim at, the hint and the way out, drawn over the camera. */
function Overlay({ camera, close, strings, children }: { camera: boolean; close(): void; strings: ReturnType<typeof useStrings>["scanner"]; children?: ReactNode }) {
  const insets = useSafeAreaInsets();
  return (
    <View style={{ flex: 1, paddingTop: insets.top, paddingBottom: insets.bottom + 16 }}>
      <View style={{ flexDirection: "row", alignItems: "center", paddingHorizontal: 8, paddingVertical: 6 }}>
        <Pressable accessibilityRole="button" accessibilityLabel={strings.cancel} onPress={close} hitSlop={8}
          style={{ width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center", backgroundColor: "rgba(0, 0, 0, 0.35)" }}>
          <Icon name="x" size={24} color={WHITE} />
        </Pressable>
        <Text style={[type.title, { color: WHITE, marginLeft: 8 }]}>{strings.title}</Text>
      </View>
      <View style={{ flex: 1, alignItems: "center", justifyContent: "center", paddingHorizontal: 32, gap: 24 }}>
        {camera
          ? <View style={{ width: 240, height: 240, borderRadius: 28, borderWidth: 3, borderColor: DIM }} />
          : children}
      </View>
      {camera && <Text style={[type.small, { color: DIM, textAlign: "center", paddingHorizontal: 32 }]}>{strings.hint}</Text>}
    </View>
  );
}
