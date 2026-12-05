import { encryptedStore } from "./encryptedStore";
import { NotificationStorageError, type NotificationRecord, type NotificationStore } from "./notificationRecord";

export function createNotificationStore(): NotificationStore {
  return encryptedStore<NotificationRecord>({ key: "synchord.phone.notification-key.v1", service: "synchord.phone.notifications",
    folder: "SynchordNotifications", file: "notifications.aes", aad: "Synchord Android notification ownership v1", limit: 32768,
    failure: () => new NotificationStorageError() });
}
