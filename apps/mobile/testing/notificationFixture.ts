import { vi } from "vitest";
import type { PhoneBootstrap, PhoneNativePushEvent, PhoneNativePushRegistration } from "../../desktop/src/phoneContract";
import { NativeNotifications, type NotificationPort, type NotificationResponse } from "../src/client/notifications";
import { defaultNotifications, type NotificationRecord } from "../src/client/notificationRecord";

export const owner = { origin: "https://fixture.tailnet.ts.net", serverId: "06c7ccfb-71c9-4c8e-a457-360c41812f69", deviceId: "338e649f-e6b6-4c2e-a2cf-120c60802a42" };
export const registrationId = "fca9746b-e3e2-4b68-9604-8b2b28340f68", eventId = "0d5cfec4-fbf7-4131-9968-1a58ebd4c936";
export const now = 1700000000000;
export const savedRegistration = (): NotificationRecord => ({ version: 1, owner, enabled: true, preferences: { ...defaultNotifications }, unregisterPending: false, handled: [],
  registration: { projectId: "synchord-fixture", token: "fixture-registration-token", registrationId } });
export const data = () => ({ synchordVersion: "1", registrationId, eventId, expiresAtUnixMs: String(now + 300000) });
export const response = (): NotificationResponse => ({ identifier: "google-message-fixture", defaultAction: true, data: data() });
export const event = (): PhoneNativePushEvent => ({ version: 1, eventId, kind: "turn_completed", sessionId: "session", turnId: "turn", expiresAtUnixMs: now + 300000 });
export function notificationFixture(raw?: unknown, configured = true) {
  let saved = raw, token = "fixture-registration-token", clock = now, tokenListener: ((token: string) => void) | undefined,
    responseListener: ((response: NotificationResponse) => void) | undefined, last: NotificationResponse | undefined, presentation: ((data: unknown) => boolean) | undefined;
  const store = { load: vi.fn(async () => saved), save: vi.fn(async (value: NotificationRecord) => { saved = structuredClone(value); }), clear: vi.fn(async () => { saved = undefined; }) };
  const port = { ...(configured ? { projectId: "synchord-fixture" } : {}), prepare: vi.fn(async () => {}), autoInit: vi.fn(async (_enabled: boolean) => {}), channel: vi.fn(async () => {}),
    permission: vi.fn(async () => ({ granted: true, canAskAgain: true })), requestPermission: vi.fn(async () => ({ granted: true, canAskAgain: true })),
    token: vi.fn(async () => token), deleteToken: vi.fn(async () => {}), dismissAll: vi.fn(async () => {}),
    lastResponse: vi.fn(() => last), clearResponse: vi.fn((id: string) => { if (last?.identifier === id) last = undefined; }),
    responses: vi.fn((listener: (r: NotificationResponse) => void) => { responseListener = listener; return () => { responseListener = undefined; }; }),
    tokens: vi.fn((listener: (t: string) => void) => { tokenListener = listener; return () => { tokenListener = undefined; }; }),
    presentation: vi.fn((allowed: (v: unknown) => boolean) => { presentation = allowed; }),
  } satisfies NotificationPort;
  const bootstrap: PhoneBootstrap = { protocolVersion: 1, serverId: owner.serverId, bootId: "fixture", device: { id: owner.deviceId, name: "Fixture", createdAtUnixMs: now, lastSeenAtUnixMs: now, pushSubscribed: false },
    features: ["native_push"], service: { connected: true, connectionId: "service" }, push: { available: false }, nativePush: { provider: "fcm", configured: true, available: true, projectId: "synchord-fixture" } };
  const gateway = { bootstrap: vi.fn(async () => bootstrap), registerNativePush: vi.fn(async (_p: PhoneNativePushRegistration) => ({ subscribed: true as const, registrationId })),
    unregisterNativePush: vi.fn(async () => ({ subscribed: false as const })), nativePushEvent: vi.fn(async (_id: string) => event()) };
  const client = new NativeNotifications(store, port, () => clock);
  return { client, store, port, gateway, bootstrap, saved: () => saved as NotificationRecord | undefined, last: () => last,
    async connect() { await client.initialize(); client.bind(owner); client.setForeground(true); client.attach(gateway, owner); await client.settled(); },
    clock(v: number) { clock = v; }, canPresent(v: unknown) { return presentation?.(v) ?? false; },
    token(value: string) { token = value; tokenListener?.(value); },
    lastResponse(value: NotificationResponse) { last = value; },
    async receive(value = response()) { last = value; await client.receive(value); await client.settled(); },
    emitResponse(value = response()) { last = value; responseListener?.(value); },
  };
}
export const deferred = <T,>() => { let resolve!: (value: T) => void, reject!: (cause: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; };
