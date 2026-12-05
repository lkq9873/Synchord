// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LocaleProvider } from "../locale";
import type { PhoneBootstrap } from "../phoneContract";
import { GatewayError, type Gateway } from "./gateway";
import { enableNotifications, forgetNotifications, pushBlock } from "./notifications";
import { PhoneSettings } from "./PhoneSettings";

const keyBytes = (first: number) => Uint8Array.from({ length: 65 }, (_, index) => (first + index) % 256);
const base64url = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const COMPUTER_KEY = keyBytes(4);

const bootstrap = (push: Partial<PhoneBootstrap["push"]> = {}, overrides: Partial<PhoneBootstrap> = {}): PhoneBootstrap => ({
  protocolVersion: 1, serverId: "0123456789abcdef", bootId: "b1",
  device: { id: "d1", name: "iPhone", createdAtUnixMs: 1, lastSeenAtUnixMs: 2, pushSubscribed: false },
  features: ["pairing", "sessions", "operations", "workflows", "push"],
  service: { connected: true, connectionId: "c1" },
  push: { available: true, applicationServerKey: base64url(COMPUTER_KEY), ...push },
  ...overrides,
});

class FakeSubscription {
  unsubscribed = false;
  readonly options: { applicationServerKey: ArrayBuffer };
  constructor(readonly endpoint: string, key: Uint8Array, private readonly gone: () => void) {
    this.options = { applicationServerKey: Uint8Array.from(key).buffer };
  }
  toJSON() { return { endpoint: this.endpoint, expirationTime: null, keys: { p256dh: "P256", auth: "AUTH" } }; }
  async unsubscribe() { this.unsubscribed = true; this.gone(); return true; }
}

/** The parts of a browser Web Push needs, as a Home Screen page on iOS has them. */
function browser(options: { permission?: NotificationPermission; granted?: boolean; existingKey?: Uint8Array } = {}) {
  let current: FakeSubscription | null = null;
  let made = 0;
  const make = (key: Uint8Array) => {
    made += 1;
    const next: FakeSubscription = new FakeSubscription(`https://web.push.apple.com/endpoint-${made}`, key, () => { if (current === next) current = null; });
    current = next;
    return next;
  };
  const existing = options.existingKey ? make(options.existingKey) : undefined;
  const subscribe = vi.fn(async (asked: { userVisibleOnly: boolean; applicationServerKey: Uint8Array }) => make(asked.applicationServerKey));
  const registration = { pushManager: { getSubscription: async () => current, subscribe } };
  const requestPermission = vi.fn(async () => options.granted === false ? "denied" : "granted");
  vi.stubGlobal("Notification", { permission: options.permission ?? "default", requestPermission });
  vi.stubGlobal("PushManager", class {});
  Object.defineProperty(navigator, "serviceWorker", { configurable: true, value: { getRegistration: async () => registration, ready: Promise.resolve(registration) } });
  return { subscribe, requestPermission, existing, current: () => current };
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(navigator, "serviceWorker");
});

const sent = (endpoint: string) => ({
  subscription: { endpoint, expirationTime: null, keys: { p256dh: "P256", auth: "AUTH" } },
  notifications: { approval: true, input: true, turnCompleted: true },
});

describe("turning notifications on", () => {
  it("subscribes with the computer's key and gives the computer the subscription", async () => {
    const phone = browser();
    const subscribePush = vi.fn(async () => undefined);
    await expect(enableNotifications({ subscribePush }, bootstrap())).resolves.toBe(true);
    const asked = phone.subscribe.mock.calls[0][0];
    expect(asked.userVisibleOnly).toBe(true);
    expect([...asked.applicationServerKey]).toEqual([...COMPUTER_KEY]);
    expect(subscribePush).toHaveBeenCalledWith(sent("https://web.push.apple.com/endpoint-1"));
  });

  it("asks nothing of the computer when the person does not allow them", async () => {
    const phone = browser({ granted: false });
    const subscribePush = vi.fn(async () => undefined);
    await expect(enableNotifications({ subscribePush }, bootstrap())).resolves.toBe(false);
    expect(phone.subscribe).not.toHaveBeenCalled();
    expect(subscribePush).not.toHaveBeenCalled();
  });

  it("gives the same subscription again while they are on, which resumes one the provider refused", async () => {
    const phone = browser({ existingKey: COMPUTER_KEY });
    const subscribePush = vi.fn(async () => undefined);
    await enableNotifications({ subscribePush }, bootstrap());
    expect(phone.subscribe).not.toHaveBeenCalled();
    expect(subscribePush).toHaveBeenCalledWith(sent("https://web.push.apple.com/endpoint-1"));
  });

  it("replaces a subscription made for another computer's key", async () => {
    const phone = browser({ existingKey: keyBytes(90) });
    const subscribePush = vi.fn(async () => undefined);
    await enableNotifications({ subscribePush }, bootstrap());
    expect(phone.existing!.unsubscribed).toBe(true);
    expect(subscribePush).toHaveBeenCalledWith(sent("https://web.push.apple.com/endpoint-2"));
  });

  it("gets a subscription of its own when an earlier pairing of this phone still holds this one", async () => {
    const phone = browser({ existingKey: COMPUTER_KEY });
    const subscribePush = vi.fn(async (body: unknown) => {
      if ((body as ReturnType<typeof sent>).subscription.endpoint.endsWith("endpoint-1")) {
        throw new GatewayError(409, "subscription_conflict", "This push endpoint is already paired to another device. Revoke that device on the desktop.");
      }
    });
    await expect(enableNotifications({ subscribePush }, bootstrap())).resolves.toBe(true);
    expect(phone.existing!.unsubscribed).toBe(true);
    expect(subscribePush).toHaveBeenLastCalledWith(sent("https://web.push.apple.com/endpoint-2"));
    // Any other refusal is the computer's to say.
    const refused = vi.fn(async () => { throw new GatewayError(503, "push_unavailable", "Secure Web Push storage is unavailable."); });
    await expect(enableNotifications({ subscribePush: refused }, bootstrap())).rejects.toThrow("Secure Web Push storage is unavailable.");
    expect(refused).toHaveBeenCalledTimes(1);
  });

  it("says why they cannot be turned on here", () => {
    expect(pushBlock(bootstrap())).toBe("unsupported");
    browser();
    expect(pushBlock(bootstrap())).toBeUndefined();
    expect(pushBlock(bootstrap({ available: false, applicationServerKey: undefined, reason: "Secure Web Push storage is unavailable." }))).toBe("unavailable");
    expect(pushBlock(bootstrap({}, { features: ["pairing", "sessions"] }))).toBe("unavailable");
    browser({ permission: "denied" });
    expect(pushBlock(bootstrap())).toBe("denied");
  });
});

describe("a phone that forgets its computer", () => {
  it("has the computer stop notifying it first, and is never kept from forgetting", async () => {
    const phone = browser({ existingKey: COMPUTER_KEY });
    const unsubscribePush = vi.fn(async () => undefined);
    await forgetNotifications({ unsubscribePush });
    expect(unsubscribePush).toHaveBeenCalledTimes(1);
    expect(phone.existing!.unsubscribed).toBe(true);
    // Unreachable, or silent: forgetting goes on.
    await expect(forgetNotifications({ unsubscribePush: async () => { throw new TypeError("Load failed"); } })).resolves.toBeUndefined();
    await expect(forgetNotifications({ unsubscribePush: () => new Promise<void>(() => undefined) }, 10)).resolves.toBeUndefined();
  });
});

describe("the phone's own settings", () => {
  const device = { token: "t", deviceId: "d1", name: "iPhone", serverId: "0123456789abcdef" };
  const sheet = (state: PhoneBootstrap, gateway: Partial<Gateway>, onRefresh = vi.fn()) => (
    <LocaleProvider locale="en"><PhoneSettings bootstrap={state} device={device} gateway={gateway as Gateway} onClose={vi.fn()} onForget={vi.fn()} onRefresh={onRefresh} /></LocaleProvider>
  );

  it("says in the computer's words why it cannot send them", () => {
    browser();
    const onRefresh = vi.fn();
    render(sheet(bootstrap({ available: false, applicationServerKey: undefined, reason: "Secure Web Push storage is unavailable." }), {}, onRefresh));
    expect(screen.getByText("Your computer cannot send notifications: Secure Web Push storage is unavailable.")).toBeTruthy();
    expect(screen.queryByRole("switch")).toBeNull();
    // What the computer says of this phone is read again as the sheet opens.
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it("turns them on, and shows them on as the computer has them", async () => {
    browser();
    const subscribePush = vi.fn(async () => undefined);
    const onRefresh = vi.fn();
    render(sheet(bootstrap(), { subscribePush }, onRefresh));
    const toggle = screen.getByRole<HTMLInputElement>("switch");
    expect(toggle.checked).toBe(false);
    await act(async () => { fireEvent.click(toggle); });
    await waitFor(() => expect(subscribePush).toHaveBeenCalledTimes(1));
    expect(screen.getByRole<HTMLInputElement>("switch").checked).toBe(true);
    expect(onRefresh).toHaveBeenCalledTimes(2);
    // A sheet opened later shows what the computer keeps, not what an earlier reading said.
    cleanup();
    render(sheet(bootstrap({}, { device: { id: "d1", name: "iPhone", createdAtUnixMs: 1, lastSeenAtUnixMs: 2, pushSubscribed: true } }), { subscribePush }));
    expect(screen.getByRole<HTMLInputElement>("switch").checked).toBe(true);
  });

  it("shows the computer's trouble sending one, and gives it the subscription again", async () => {
    browser({ existingKey: COMPUTER_KEY });
    const subscribePush = vi.fn(async () => undefined);
    render(sheet(bootstrap({ lastError: "The Web Push provider rejected a request (403). Re-subscribe on the phone." },
      { device: { id: "d1", name: "iPhone", createdAtUnixMs: 1, lastSeenAtUnixMs: 2, pushSubscribed: true } }), { subscribePush }));
    expect(screen.getByText("Your computer had trouble sending one: The Web Push provider rejected a request (403). Re-subscribe on the phone.")).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Turn on again" })); });
    await waitFor(() => expect(subscribePush).toHaveBeenCalledWith(sent("https://web.push.apple.com/endpoint-1")));
  });
});
