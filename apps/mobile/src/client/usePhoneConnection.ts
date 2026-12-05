import { useEffect, useMemo, useSyncExternalStore } from "react";
import { AppState } from "react-native";
import { randomUUID } from "expo-crypto";
import type { Gateway } from "../../../../packages/phone-client/gateway";
import { PhoneConnection } from "../../../../packages/phone-client/connection";
import type { NativePairing } from "./pairing";
import type { DesktopWay } from "./transport";

/** Shared with every future native screen; layout does not own the connection. */
export function usePhoneConnection(gateway: Gateway, device: NativePairing, way: Pick<DesktopWay, "makeSocket" | "origin">) {
  const client = useMemo(() => new PhoneConnection(gateway, { origin: way.origin, serverId: device.serverId, deviceId: device.deviceId,
    makeSocket: way.makeSocket, requestId: randomUUID }), [gateway, way, device.serverId, device.deviceId]);
  const view = useSyncExternalStore(client.subscribe, client.snapshot, client.snapshot);
  useEffect(() => {
    client.setForeground(AppState.currentState === "active");
    const subscription = AppState.addEventListener("change", (next) => client.setForeground(next === "active"));
    // Pause rather than dispose: React's development effect replay resumes the
    // same memoized client. Pausing invalidates every old asynchronous callback.
    return () => { subscription.remove(); client.setForeground(false); };
  }, [client]);
  return { client, view };
}
