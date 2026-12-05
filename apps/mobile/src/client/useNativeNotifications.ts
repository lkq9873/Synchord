import { createContext, useContext, useEffect, useSyncExternalStore } from "react";
import { AppState } from "react-native";
import type { Gateway } from "../../../../packages/phone-client/gateway";
import type { NativePairing } from "./pairing";
import type { NativeNotifications, NotificationView } from "./notifications";

export const NativeNotificationsContext = createContext<NativeNotifications | undefined>(undefined);
const empty: NotificationView = { loaded: false, connected: false, enabled: false, busy: false, registered: false, stopping: false, preferences: { approval: true, input: true, turnCompleted: true }, pending: false };
const noopSubscribe = () => () => {}, emptySnapshot = () => empty;
export function useNotificationView() {
  const notifications = useContext(NativeNotificationsContext);
  const view = useSyncExternalStore(notifications?.subscribe ?? noopSubscribe, notifications?.snapshot ?? emptySnapshot, notifications?.snapshot ?? emptySnapshot);
  return { notifications, notificationView: view };
}
export function useNativeNotificationLifecycle(notifications: NativeNotifications, device?: NativePairing) {
  useEffect(() => { void notifications.initialize(); }, [notifications]);
  useEffect(() => { notifications.bind(device); }, [notifications, device?.origin, device?.serverId, device?.deviceId]);
  useEffect(() => {
    notifications.setForeground(AppState.currentState === "active");
    const sub = AppState.addEventListener("change", (state) => notifications.setForeground(state === "active"));
    return () => { sub.remove(); notifications.setForeground(false); };
  }, [notifications]);
}
export function useNotificationGateway(gateway: Gateway, device: NativePairing, ready: boolean) {
  const notifications = useContext(NativeNotificationsContext);
  useEffect(() => ready ? notifications?.attach(gateway, device) : undefined, [notifications, gateway, device.origin, device.serverId, device.deviceId, ready]);
}
