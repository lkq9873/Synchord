import { PHONE_NOTIFICATION_LOCALES, type PhoneNativePushEvent, type PhoneNativePushRegistration,
  type PhoneNotificationLocale } from "../../../src/phoneContract";
import { invalidRequest, objectFields, PhoneError, UUID } from "./policy";
import { identifier } from "./rpc";

export const fcmProject = (value: unknown): value is string => typeof value === "string" && /^[a-z][a-z0-9-]{4,28}[a-z0-9]$/.test(value);
export const fcmToken = (value: unknown): value is string => typeof value === "string" && /^[\x21-\x7e]{16,4096}$/.test(value);
export const nativePushUnavailable = () => new PhoneError(503, "native_push_unavailable", "Android notifications are unavailable. Check the desktop configuration.");
export function nativeRegistration(raw: unknown): PhoneNativePushRegistration {
  const p = objectFields(raw, ["provider", "projectId", "token", "notifications", "locale"]);
  const n = objectFields(p.notifications, ["approval", "input", "turnCompleted"]);
  if (p.provider !== "fcm" || !fcmProject(p.projectId) || !fcmToken(p.token)
    || [n.approval, n.input, n.turnCompleted].some((v) => typeof v !== "boolean")
    || (p.locale !== undefined && !PHONE_NOTIFICATION_LOCALES.includes(p.locale as PhoneNotificationLocale))) invalidRequest();
  return { provider: "fcm", projectId: p.projectId, token: p.token, notifications: {
    approval: n.approval as boolean, input: n.input as boolean, turnCompleted: n.turnCompleted as boolean },
    ...(p.locale !== undefined ? { locale: p.locale as PhoneNotificationLocale } : {}) };
}
export function nativeEvent(raw: unknown): PhoneNativePushEvent {
  const e = objectFields(raw, ["version", "eventId", "kind", "sessionId", "turnId", "requestId", "expiresAtUnixMs"]);
  if (e.version !== 1 || typeof e.eventId !== "string" || !UUID.test(e.eventId) || !identifier(e.sessionId)
    || !["approval", "input", "turn_completed"].includes(e.kind as string)
    || (e.turnId !== undefined && !identifier(e.turnId))
    || (e.requestId !== undefined && (typeof e.requestId !== "string" || !UUID.test(e.requestId)))
    || (e.kind === "turn_completed" ? !identifier(e.turnId) || e.requestId !== undefined : e.requestId === undefined)
    || !Number.isSafeInteger(e.expiresAtUnixMs) || Number(e.expiresAtUnixMs) < 0) invalidRequest();
  return e as PhoneNativePushEvent;
}
/** Generic words only: what needs the person, never which conversation or what it asked. */
const BODIES: Record<PhoneNotificationLocale, Record<PhoneNativePushEvent["kind"], string>> = {
  "zh-Hans": { approval: "有一项操作等你批准。", input: "Agent 有问题等你回答。", turn_completed: "一轮对话已完成。" },
  en: { approval: "A conversation needs approval.", input: "A conversation needs your answer.", turn_completed: "A conversation turn has finished." },
  ja: { approval: "承認を待っている操作があります。", input: "Agent が回答を待っています。", turn_completed: "会話のターンが完了しました。" },
};
export const nativeBody = (kind: PhoneNativePushEvent["kind"], locale: PhoneNotificationLocale = "en") => BODIES[locale][kind];
