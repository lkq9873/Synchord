import * as Notifications from "expo-notifications";
import Constants from "expo-constants";
import { NativeModules } from "react-native";
import { pushProject } from "../../../../packages/phone-client/notification";
import { NativeNotifications, type NotificationPort, type NotificationResponse } from "./notifications";
import { createNotificationStore } from "./notificationStore";

const bounded = async <T,>(work: Promise<T>): Promise<T> => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try { return await Promise.race([work, new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error("Notification service unavailable")), 20000); })]); }
  finally { clearTimeout(timer); }
};
function response(value: Notifications.NotificationResponse | null): NotificationResponse | undefined {
  if (!value) return;
  return { identifier: value.notification.request.identifier, defaultAction: value.actionIdentifier === Notifications.DEFAULT_ACTION_IDENTIFIER,
    data: value.notification.request.content.data };
}
export function createNativeNotifications(): NativeNotifications {
  const project = Constants.expoConfig?.extra?.synchordFirebase?.projectId;
  const projectId = pushProject(project) ? project : undefined;
  let tokenWork: Promise<unknown> = Promise.resolve();
  const serialToken = <T,>(work: () => Promise<T>): Promise<T> => {
    const next = tokenWork.then(work); tokenWork = next.catch(() => undefined); return bounded(next);
  };
  const autoInit = async (enabled: boolean) => {
    if (!projectId) return;
    const control = NativeModules.SynchordNotificationControl;
    if (typeof control?.setAutoInitEnabled !== "function") throw new Error("Notification service unavailable");
    await control.setAutoInitEnabled(enabled);
  };
  const port: NotificationPort = {
    projectId,
    prepare: async () => { await Notifications.setAutoServerRegistrationEnabledAsync(false); await autoInit(false); },
    autoInit,
    channel: async () => { await Notifications.setNotificationChannelAsync("synchord-events", {
      name: "Synchord", importance: Notifications.AndroidImportance.HIGH, lockscreenVisibility: Notifications.AndroidNotificationVisibility.PRIVATE,
      description: "Approval, question and turn-completion reminders from your paired desktop.", sound: "default", vibrationPattern: [0, 200],
    }); },
    permission: () => Notifications.getPermissionsAsync(),
    requestPermission: () => Notifications.requestPermissionsAsync(),
    token: async () => { const token = await serialToken(Notifications.getDevicePushTokenAsync); if (token.type !== "android" || typeof token.data !== "string") throw new Error("Notification service unavailable"); return token.data; },
    deleteToken: () => serialToken(Notifications.unregisterForNotificationsAsync),
    dismissAll: () => Notifications.dismissAllNotificationsAsync(),
    lastResponse: () => response(Notifications.getLastNotificationResponse()),
    clearResponse: (identifier) => { if (Notifications.getLastNotificationResponse()?.notification.request.identifier === identifier) Notifications.clearLastNotificationResponse(); },
    responses: (listener) => { const sub = Notifications.addNotificationResponseReceivedListener((value) => { const normalized = response(value); if (normalized) listener(normalized); }); return () => sub.remove(); },
    tokens: (listener) => { const sub = Notifications.addPushTokenListener((token) => { if (token.type === "android" && typeof token.data === "string") listener(token.data); }); return () => sub.remove(); },
    presentation: (allowed) => Notifications.setNotificationHandler({ handleNotification: async (notification) => {
      const show = allowed(notification.request.content.data);
      return { shouldPlaySound: false, shouldSetBadge: false, shouldShowBanner: show, shouldShowList: show };
    } }),
  };
  return new NativeNotifications(createNotificationStore(), port);
}

// Suppress foreground messages while protected pairing/consent is loading.
Notifications.setNotificationHandler({ handleNotification: async () => ({ shouldPlaySound: false, shouldSetBadge: false, shouldShowBanner: false, shouldShowList: false }) });
