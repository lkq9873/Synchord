import { afterEach, describe, expect, it, vi } from "vitest";
import { createNativeNotifications } from "../src/client/expoNotifications";
import { data, event, now, owner, registrationId, savedRegistration } from "./notificationFixture";
import type { NativeNotifications } from "../src/client/notifications";

const sdk = vi.hoisted(() => {
  const value = { permission: { granted: true, canAskAgain: true }, last: null as any, response: undefined as any, token: undefined as any, handler: undefined as any,
    saved: undefined as any, config: { extra: { synchordFirebase: { projectId: "synchord-fixture" } } } as any };
  return { value, setAutoServerRegistrationEnabledAsync: vi.fn(async () => {}), setNotificationChannelAsync: vi.fn(async () => {}),
    getPermissionsAsync: vi.fn(async () => value.permission), requestPermissionsAsync: vi.fn(async () => ({ granted: true, canAskAgain: true })),
    getDevicePushTokenAsync: vi.fn(async () => ({ type: "android", data: "fixture-registration-token" })), getExpoPushTokenAsync: vi.fn(),
    unregisterForNotificationsAsync: vi.fn(async () => {}), dismissAllNotificationsAsync: vi.fn(async () => {}),
    getLastNotificationResponse: vi.fn(() => value.last), clearLastNotificationResponse: vi.fn(() => { value.last = null; }),
    addNotificationResponseReceivedListener: vi.fn((fn) => { value.response = fn; return { remove() { value.response = undefined; } }; }),
    addPushTokenListener: vi.fn((fn) => { value.token = fn; return { remove() { value.token = undefined; } }; }),
    setNotificationHandler: vi.fn((h) => { value.handler = h; }), store: { load: vi.fn(async () => value.saved), save: vi.fn(async (v) => { value.saved = structuredClone(v); }), clear: vi.fn(async () => { value.saved = undefined; }) },
  };
});
vi.mock("expo-notifications", () => ({ ...sdk, DEFAULT_ACTION_IDENTIFIER: "expo-default", AndroidImportance: { HIGH: 4 }, AndroidNotificationVisibility: { PRIVATE: 0 } }));
vi.mock("expo-constants", () => ({ default: { get expoConfig() { return sdk.value.config; } } }));
vi.mock("../src/client/notificationStore", () => ({ createNotificationStore: () => sdk.store }));
let client: NativeNotifications | undefined;
afterEach(() => { client?.dispose(); client = undefined; vi.useRealTimers(); vi.clearAllMocks(); sdk.value.saved = undefined; sdk.value.last = null; sdk.value.config = { extra: { synchordFirebase: { projectId: "synchord-fixture" } } }; sdk.value.permission = { granted: true, canAskAgain: true }; });
const notification = () => ({ request: { identifier: "firebase-fixture", content: { data: { ...data(), "google.message_id": "provider-message", url: "https://elsewhere.example" } }, trigger: { type: "push" } } });
const response = () => ({ actionIdentifier: "expo-default", notification: notification() });
async function fixture(saved?: unknown) {
  vi.useFakeTimers(); vi.setSystemTime(now); sdk.value.saved = saved;
  client = createNativeNotifications(); await client.initialize(); client.bind(owner); client.setForeground(true);
  const gateway = { bootstrap: vi.fn(async () => ({ protocolVersion: 1 as const, serverId: owner.serverId, bootId: "fixture", device: { id: owner.deviceId },
    features: ["native_push"], nativePush: { provider: "fcm", configured: true, available: true, projectId: "synchord-fixture" } } as any)),
    registerNativePush: vi.fn(async () => ({ subscribed: true as const, registrationId })), unregisterNativePush: vi.fn(async () => ({ subscribed: false as const })),
    nativePushEvent: vi.fn(async () => event()) };
  client.attach(gateway, owner); await client.settled(); return { client, gateway };
}
describe("Expo 57 direct Android notification adapter (SDK fixture, no device)", () => {
  it("disables Expo auto-server registration, uses only native FCM tokens and configures the channel first", async () => {
    const f = await fixture(); expect(sdk.setAutoServerRegistrationEnabledAsync).toHaveBeenCalledExactlyOnceWith(false);
    expect(sdk.getDevicePushTokenAsync).not.toHaveBeenCalled(); await f.client.enable(); await f.client.settled();
    expect(sdk.getExpoPushTokenAsync).not.toHaveBeenCalled(); expect(sdk.getDevicePushTokenAsync).toHaveBeenCalledOnce();
    expect(sdk.setNotificationChannelAsync.mock.invocationCallOrder[0]).toBeLessThan(sdk.getDevicePushTokenAsync.mock.invocationCallOrder[0]);
    expect(sdk.setNotificationChannelAsync).toHaveBeenCalledWith("synchord-events", expect.objectContaining({ importance: 4, lockscreenVisibility: 0 }));
  });
  it("creates the channel before explicitly requesting Android notification permission", async () => {
    sdk.value.permission = { granted: false, canAskAgain: true }; const f = await fixture(); await f.client.enable(); await f.client.settled();
    expect(sdk.setNotificationChannelAsync.mock.invocationCallOrder[0]).toBeLessThan(sdk.requestPermissionsAsync.mock.invocationCallOrder[0]);
  });
  it("reads the synchronous cold Firebase extras and never follows their URL", async () => {
    sdk.value.last = response(); const f = await fixture(savedRegistration());
    expect(f.gateway.nativePushEvent).toHaveBeenCalledExactlyOnceWith(event().eventId); expect(f.client.snapshot().target).toEqual(event()); expect(sdk.clearLastNotificationResponse).toHaveBeenCalledOnce();
    expect(sdk.value.saved.pending).not.toHaveProperty("url");
  });
  it("normalizes warm responses and updates a rotated Android token without any Expo relay", async () => {
    const f = await fixture(savedRegistration()); sdk.value.response(response()); await Promise.resolve(); await f.client.settled();
    expect(f.client.snapshot().target?.sessionId).toBe("session");
    sdk.getDevicePushTokenAsync.mockResolvedValueOnce({ type: "android", data: "new-fixture-registration-token" }); sdk.value.token({ type: "android", data: "new-fixture-registration-token" });
    await f.client.settled(); expect(sdk.value.saved.registration.token).toBe("new-fixture-registration-token"); expect(sdk.getExpoPushTokenAsync).not.toHaveBeenCalled();
  });
  it("presents only an enabled current enrollment, with no foreground sound or automatic action", async () => {
    const f = await fixture(savedRegistration());
    expect(await sdk.value.handler.handleNotification(notification())).toEqual({ shouldPlaySound: false, shouldSetBadge: false, shouldShowBanner: true, shouldShowList: true });
    await f.client.disable(); await f.client.settled(); expect((await sdk.value.handler.handleNotification(notification())).shouldShowBanner).toBe(false);
    expect(sdk.unregisterForNotificationsAsync).toHaveBeenCalled(); expect(sdk.dismissAllNotificationsAsync).toHaveBeenCalledOnce();
  });
  it("suppresses unconfigured tokens and opaque provider errors in the UI", async () => {
    sdk.value.config = { extra: { synchordFirebase: null } }; const unconfigured = await fixture(); await unconfigured.client.enable();
    expect(sdk.getDevicePushTokenAsync).not.toHaveBeenCalled(); expect(unconfigured.client.snapshot().problem).toBe("app_configuration");
    unconfigured.client.dispose(); sdk.value.config = { extra: { synchordFirebase: { projectId: "synchord-fixture" } } };
    sdk.getDevicePushTokenAsync.mockRejectedValueOnce(new Error("provider-private-configuration")); const f = await fixture(savedRegistration());
    expect(f.client.snapshot().problem).toBe("token"); expect(JSON.stringify(f.client.snapshot())).not.toContain("provider-private");
  });
});
