import type { PhoneNativePushRegistration } from "../../../desktop/src/phoneContract";
import { pairedOrigin } from "../../../../packages/phone-client/nativePairing";
import { pushProject, pushToken, pushUuid, type NotificationHint } from "../../../../packages/phone-client/notification";

export type NotificationOwner = { origin: string; serverId: string; deviceId: string };
export type NotificationPreferences = PhoneNativePushRegistration["notifications"];
export const defaultNotifications: NotificationPreferences = { approval: true, input: true, turnCompleted: true };
export type NotificationRecord = { version: 1; owner: NotificationOwner; enabled: boolean; preferences: NotificationPreferences;
  registration?: { projectId: string; token: string; registrationId?: string };
  unregisterPending: boolean; pending?: NotificationHint; handled: NotificationHint[] };
export interface NotificationStore { load(): Promise<unknown>; save(value: NotificationRecord): Promise<void>; clear(): Promise<void> }
export class NotificationStorageError extends Error { constructor() { super("Secure notification storage unavailable"); } }
export const sameNotificationOwner = (a?: NotificationOwner, b?: NotificationOwner) => !!a && !!b && a.origin === b.origin && a.serverId === b.serverId && a.deviceId === b.deviceId;
export const notificationOwner = (v: NotificationOwner): NotificationOwner => {
  if (!pairedOrigin(v.origin)) throw new NotificationStorageError();
  return { origin: v.origin, serverId: v.serverId, deviceId: v.deviceId };
};
const object = (v: unknown, fields: string[]): Record<string, any> => {
  if (!v || typeof v !== "object" || Array.isArray(v) || Object.keys(v).some((k) => !fields.includes(k))) throw new NotificationStorageError();
  return v as Record<string, any>;
};
export function notificationPreferences(value: unknown): NotificationPreferences {
  const n = object(value, ["approval", "input", "turnCompleted"]);
  if ([n.approval, n.input, n.turnCompleted].some((v) => typeof v !== "boolean")) throw new NotificationStorageError();
  return { approval: n.approval, input: n.input, turnCompleted: n.turnCompleted };
}
function readHint(raw: unknown): NotificationHint {
  const h = object(raw, ["registrationId", "eventId", "expiresAtUnixMs"]);
  if (!pushUuid(h.registrationId) || !pushUuid(h.eventId) || !Number.isSafeInteger(h.expiresAtUnixMs) || h.expiresAtUnixMs < 1) throw new NotificationStorageError();
  return { registrationId: h.registrationId, eventId: h.eventId, expiresAtUnixMs: h.expiresAtUnixMs };
}
export function readNotificationRecord(raw: unknown): NotificationRecord {
  const r = object(raw, ["version", "owner", "enabled", "preferences", "registration", "unregisterPending", "pending", "handled"]);
  const o = object(r.owner, ["origin", "serverId", "deviceId"]);
  if (r.version !== 1 || typeof o.origin !== "string" || !pairedOrigin(o.origin) || !pushUuid(o.serverId) || !pushUuid(o.deviceId)
    || typeof r.enabled !== "boolean" || typeof r.unregisterPending !== "boolean" || (r.enabled && r.unregisterPending)
    || !Array.isArray(r.handled) || r.handled.length > 32) throw new NotificationStorageError();
  let registration: NotificationRecord["registration"];
  if (r.registration !== undefined) {
    const e = object(r.registration, ["projectId", "token", "registrationId"]);
    if (!pushProject(e.projectId) || !pushToken(e.token) || (e.registrationId !== undefined && !pushUuid(e.registrationId))) throw new NotificationStorageError();
    registration = { projectId: e.projectId, token: e.token, ...(e.registrationId ? { registrationId: e.registrationId } : {}) };
  }
  const handled = r.handled.map(readHint);
  if (new Set(handled.map((h) => `${h.registrationId}/${h.eventId}`)).size !== handled.length) throw new NotificationStorageError();
  return { version: 1, owner: notificationOwner(o as NotificationOwner), enabled: r.enabled, preferences: notificationPreferences(r.preferences),
    ...(registration ? { registration } : {}), unregisterPending: r.unregisterPending,
    ...(r.pending !== undefined ? { pending: readHint(r.pending) } : {}), handled };
}
