import { NATIVE_PUSH_EVENT_LIFETIME_MS, type PhoneNativePushEvent, type PhoneState } from "../../apps/desktop/src/phoneContract";

export const pushUuid = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value);
export const pushProject = (value: unknown): value is string => typeof value === "string" && /^[a-z][a-z0-9-]{4,28}[a-z0-9]$/.test(value);
export const pushToken = (value: unknown): value is string => typeof value === "string" && /^[\x21-\x7e]{16,4096}$/.test(value);
export type NotificationHint = { registrationId: string; eventId: string; expiresAtUnixMs: number };

/** Firebase extras include Google bookkeeping. Copy only our opaque fields;
 * never interpret a notification URL, session, prompt, action or credential. */
export function notificationHint(raw: unknown): NotificationHint | undefined {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return;
  const data = raw as Record<string, unknown>;
  if (data.synchordVersion !== "1" || !pushUuid(data.registrationId) || !pushUuid(data.eventId)
    || typeof data.expiresAtUnixMs !== "string" || !/^[1-9][0-9]{0,15}$/.test(data.expiresAtUnixMs)) return;
  const expiry = Number(data.expiresAtUnixMs);
  if (!Number.isSafeInteger(expiry)) return;
  return { registrationId: data.registrationId, eventId: data.eventId, expiresAtUnixMs: expiry };
}
/** Unexpired, and not further ahead than the desktop ever sets (with five
 * minutes for a phone clock that is behind). */
export const liveHint = (hint: NotificationHint, now: number) => hint.expiresAtUnixMs > now
  && hint.expiresAtUnixMs <= now + NATIVE_PUSH_EVENT_LIFETIME_MS + 5 * 60 * 1000;
export class NotificationTargetError extends Error {
  constructor(readonly expired: boolean) { super("Notification target unavailable"); }
}
const identifier = (v: unknown): v is string => typeof v === "string" && !!v && v.length <= 1024 && !/[\p{Cc}\p{Cs}]/u.test(v);

/** HTTP, not Google, provides the target. Its identity and expiry must match
 * the original hint, and the UI still needs a fresh catalog/pending snapshot. */
export function notificationEvent(raw: unknown, hint: NotificationHint, now: number): PhoneNativePushEvent {
  const e = raw as Partial<PhoneNativePushEvent> | null;
  if (!e || e.version !== 1 || e.eventId !== hint.eventId || e.expiresAtUnixMs !== hint.expiresAtUnixMs || !liveHint(hint, now)
    || !identifier(e.sessionId) || (e.turnId !== undefined && !identifier(e.turnId))
    || (e.kind === "turn_completed" ? !identifier(e.turnId) || e.requestId !== undefined
      : !["approval", "input"].includes(e.kind ?? "") || !pushUuid(e.requestId))) throw new NotificationTargetError(!liveHint(hint, now));
  return { version: 1, eventId: e.eventId, kind: e.kind!, sessionId: e.sessionId, expiresAtUnixMs: e.expiresAtUnixMs,
    ...(e.turnId ? { turnId: e.turnId } : {}), ...(e.requestId ? { requestId: e.requestId } : {}) };
}

/** Opening a notification does not dispatch an operation. Withdrawn requests
 * and missing conversations are rejected against the current paired state. */
export function currentNotificationTarget(event: PhoneNativePushEvent, state: PhoneState, now: number): boolean {
  if (event.expiresAtUnixMs <= now || !state.catalog?.sessions.some((s) => s.sessionId === event.sessionId)) return false;
  return event.kind === "turn_completed" || (state.service.connected && state.pending.some((p) => p.kind === event.kind
    && p.requestId === event.requestId && p.request.sessionId === event.sessionId && (p.request.turnId ?? undefined) === event.turnId));
}
