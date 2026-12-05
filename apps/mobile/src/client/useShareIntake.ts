import { useEffect, useMemo } from "react";
import { AppState, Linking, Platform } from "react-native";
import type { NativePairing } from "./pairing";
import { ShareInbox, shareOwner } from "./shares";
import { ShareIntake } from "./shareIntake";
import { nativeShareIntake } from "./nativeShareIntake";

/** Forget the SDK's latest unclaimed intent as well as the encrypted inbox. */
export async function forgetShareIntake(inbox: ShareInbox): Promise<void> {
  await nativeShareIntake.clear(); await inbox.discardAll(true);
}

/** Save a captured raw Intent before its exact native acknowledgement.
 * Unlike resolved payloads, this never resolves web links. */
export function useShareIntake(inbox: ShareInbox, device?: NativePairing, enabled = true) {
  const intake = useMemo(() => new ShareIntake(inbox, nativeShareIntake), [inbox]);
  useEffect(() => {
    intake.configure(device && shareOwner(device), Platform.OS === "android" && enabled);
    if (Platform.OS !== "android" || !enabled) return;
    const read = () => { void intake.read(); };
    const urls = Linking.addEventListener("url", ({ url }) => {
      try { if (new URL(url).hostname === "expo-sharing") read(); } catch { /* Unrelated deep link. */ }
    });
    const states = AppState.addEventListener("change", (state) => { if (state === "active") read(); });
    let previous = inbox.snapshot();
    const unsubscribe = inbox.subscribe(() => {
      const next = inbox.snapshot();
      if (next.entries.length < previous.entries.length || next.loaded && !previous.loaded || !next.problem && !!previous.problem) read();
      previous = next;
    });
    // Secure pairing and inbox loading gate cold intake in NativeApp.
    read();
    return () => { intake.configure(undefined, false); unsubscribe(); urls.remove(); states.remove(); };
  }, [intake, inbox, device?.origin, device?.serverId, device?.deviceId, enabled]);
}
