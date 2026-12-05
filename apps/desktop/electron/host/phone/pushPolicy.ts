import type { PhonePushSubscriptionParams } from "../../../src/phoneContract";
import { base64url, receiverKey } from "./pushCrypto";
import { invalidRequest, objectFields, PhoneError } from "./policy";

export function pushUnavailable(): PhoneError { return new PhoneError(503, "push_unavailable", "Web Push is unavailable. Check the desktop's phone status."); }
/** A remote client never chooses a generic fetch target or crypto algorithm. */
export function subscriptionParams(body: unknown, now: number): PhonePushSubscriptionParams {
  const p = objectFields(body, ["subscription", "notifications"]);
  const s = objectFields(p.subscription, ["endpoint", "expirationTime", "keys"]);
  const keys = objectFields(s.keys, ["p256dh", "auth"]);
  const notifications = objectFields(p.notifications, ["approval", "input", "turnCompleted"]);
  if (typeof s.endpoint !== "string" || s.endpoint.length > 2048 || /[\p{Cc}\p{Cs}\s]/u.test(s.endpoint)
    || (s.expirationTime !== null && (!Number.isSafeInteger(s.expirationTime) || Number(s.expirationTime) <= now))
    || ["approval", "input", "turnCompleted"].some((field) => typeof notifications[field] !== "boolean")) invalidRequest();
  try {
    const endpoint = new URL(s.endpoint);
    if (endpoint.origin !== "https://web.push.apple.com" || endpoint.username || endpoint.password || endpoint.hash
      || endpoint.pathname === "/") invalidRequest();
    receiverKey(keys.p256dh); base64url(keys.auth, 16);
    return { subscription: { endpoint: endpoint.href, expirationTime: s.expirationTime as number | null,
      keys: { p256dh: keys.p256dh as string, auth: keys.auth as string } }, notifications: notifications as PhonePushSubscriptionParams["notifications"] };
  } catch { return invalidRequest(); }
}
