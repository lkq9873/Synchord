import type { PhoneBootstrap, PhonePushSubscriptionParams } from "../phoneContract";
import { GatewayError, type Gateway } from "./gateway";

/** Why notifications cannot be turned on here, or nothing when they can. */
export type PushBlock = "unavailable" | "unsupported" | "denied";

export function pushBlock(bootstrap?: PhoneBootstrap): PushBlock | undefined {
  if (!bootstrap?.features.includes("push") || !bootstrap.push.available || !bootstrap.push.applicationServerKey) return "unavailable";
  if (!("serviceWorker" in navigator) || !("PushManager" in window) || !("Notification" in window)) return "unsupported";
  if (Notification.permission === "denied") return "denied";
  return undefined;
}

function serverKey(base64url: string): Uint8Array<ArrayBuffer> {
  const bytes = atob(base64url.replace(/-/g, "+").replace(/_/g, "/").padEnd(Math.ceil(base64url.length / 4) * 4, "="));
  const key = new Uint8Array(new ArrayBuffer(bytes.length));
  for (let index = 0; index < bytes.length; index += 1) key[index] = bytes.charCodeAt(index);
  return key;
}

/** Whether a subscription was made for this key; one that does not say is taken to be. */
function madeFor(subscription: PushSubscription, key: Uint8Array): boolean {
  const own = subscription.options?.applicationServerKey;
  if (!own) return true;
  const bytes = new Uint8Array(own);
  return bytes.length === key.length && bytes.every((byte, index) => byte === key[index]);
}

function asParams(subscription: PushSubscription): PhonePushSubscriptionParams {
  const json = subscription.toJSON();
  return {
    subscription: { endpoint: json.endpoint ?? "", expirationTime: json.expirationTime ?? null, keys: { p256dh: json.keys?.p256dh ?? "", auth: json.keys?.auth ?? "" } },
    notifications: { approval: true, input: true, turnCompleted: true },
  };
}

/** The page's service worker, once it runs; not waited for without end where none was registered. */
async function worker(): Promise<ServiceWorkerRegistration> {
  const registered = await navigator.serviceWorker.getRegistration();
  if (!registered) throw new Error("This page's service worker is not installed. Reload the page.");
  return navigator.serviceWorker.ready;
}

/**
 * Ask for permission (iOS asks only after the person taps), subscribe with
 * the computer's key, and give the gateway the subscription. Answers whether notifications are now on. Asked again while they
 * are on, it gives the gateway the subscription afresh, which is what resumes
 * one the provider refused.
 */
export async function enableNotifications(gateway: Pick<Gateway, "subscribePush">, bootstrap: PhoneBootstrap): Promise<boolean> {
  const key = bootstrap.push.applicationServerKey;
  if (!key) return false;
  if (await Notification.requestPermission() !== "granted") return false;
  const registration = await worker();
  const wanted = serverKey(key);
  const subscribe = () => registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: wanted });
  let subscription = await registration.pushManager.getSubscription();
  // One made for another computer's key is no use to this one.
  if (subscription && !madeFor(subscription, wanted)) {
    await subscription.unsubscribe();
    subscription = null;
  }
  subscription ??= await subscribe();
  try {
    await gateway.subscribePush(asParams(subscription));
  } catch (cause) {
    // An earlier pairing of this phone, still listed on the computer, holds
    // this subscription. It is not taken from it: this pairing gets its own.
    if (!(cause instanceof GatewayError) || cause.code !== "subscription_conflict") throw cause;
    await subscription.unsubscribe();
    subscription = await subscribe();
    await gateway.subscribePush(asParams(subscription));
  }
  return true;
}

export async function disableNotifications(gateway: Pick<Gateway, "unsubscribePush">): Promise<void> {
  await gateway.unsubscribePush();
  const registration = await navigator.serviceWorker?.getRegistration();
  await (await registration?.pushManager?.getSubscription())?.unsubscribe();
}

/**
 * Before this phone forgets its pairing: the computer would otherwise go on
 * notifying a phone that can no longer open what it is told of. Tried
 * briefly and never in the way of forgetting.
 */
export async function forgetNotifications(gateway: Pick<Gateway, "unsubscribePush">, waitMs = 3000): Promise<void> {
  await Promise.race([
    disableNotifications(gateway).catch(() => undefined),
    new Promise<void>((settle) => setTimeout(settle, waitMs)),
  ]);
}
