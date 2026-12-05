import { afterEach, describe, expect, it, vi } from "vitest";
import { GatewayError } from "../../../packages/phone-client/gateway";
import { notificationHint, notificationEvent, currentNotificationTarget } from "../../../packages/phone-client/notification";
import { readNotificationRecord } from "../src/client/notificationRecord";
import { data, deferred, event, eventId, notificationFixture, now, owner, registrationId, response, savedRegistration } from "./notificationFixture";
import type { NativeNotifications } from "../src/client/notifications";

const clients: NativeNotifications[] = [];
const fixture = (...args: Parameters<typeof notificationFixture>) => { const f = notificationFixture(...args); clients.push(f.client); return f; };
afterEach(() => { for (const client of clients.splice(0)) client.dispose(); vi.useRealTimers(); });
describe("direct native notification consent and original pairing", () => {
  it("requests no permission, Google token or registration before explicit consent", async () => {
    const f = fixture(); await f.connect();
    expect(f.port.prepare).toHaveBeenCalledOnce(); expect(f.port.permission).not.toHaveBeenCalled(); expect(f.port.requestPermission).not.toHaveBeenCalled();
    expect(f.port.token).not.toHaveBeenCalled(); expect(f.gateway.registerNativePush).not.toHaveBeenCalled(); expect(f.saved()).toBeUndefined();
    await f.client.enable(); await f.client.settled();
    expect(f.saved()).toMatchObject({ owner, enabled: true, registration: { registrationId } });
    expect(f.client.snapshot().registered).toBe(true); expect(f.gateway.registerNativePush).toHaveBeenCalledExactlyOnceWith({ provider: "fcm", projectId: "synchord-fixture", token: "fixture-registration-token", notifications: { approval: true, input: true, turnCompleted: true }, locale: "zh-Hans" });
    expect(f.canPresent(data())).toBe(true);
  });
  it("writes notifications in the app's language and re-registers when it changes", async () => {
    const f = fixture(savedRegistration()); await f.connect();
    expect(f.gateway.registerNativePush.mock.calls.at(-1)?.[0].locale).toBe("zh-Hans");
    const calls = f.gateway.registerNativePush.mock.calls.length;
    f.client.setLocale("zh-Hans"); await f.client.settled(); expect(f.gateway.registerNativePush).toHaveBeenCalledTimes(calls);
    f.client.setLocale("ja"); await f.client.settled();
    expect(f.gateway.registerNativePush).toHaveBeenCalledTimes(calls + 1); expect(f.gateway.registerNativePush.mock.calls.at(-1)?.[0].locale).toBe("ja");
    expect(f.client.snapshot().registered).toBe(true);
  });
  it("still opens a reminder tapped long after it arrived, but not one from beyond the desktop's lifetime", async () => {
    const f = fixture(savedRegistration()); await f.connect();
    const later = now + 24 * 60 * 60 * 1000; f.gateway.nativePushEvent.mockResolvedValueOnce({ ...event(), expiresAtUnixMs: later });
    f.clock(now + 3 * 60 * 60 * 1000); await f.receive({ ...response(), data: { ...data(), expiresAtUnixMs: String(later) } });
    expect(f.client.snapshot().notice).toBeUndefined(); expect(f.client.snapshot().target?.eventId).toBe(eventId);
    f.clock(now); await f.receive({ ...response(), identifier: "far", data: { ...data(), eventId: "5d2c4b8e-9f1a-4c3b-8d7e-6a5b4c3d2e1f", expiresAtUnixMs: String(now + 25 * 60 * 60 * 1000) } });
    expect(f.client.snapshot().notice).toBe("expired");
  });
  it("keeps an unconfigured APK usable without calling Firebase", async () => {
    const f = fixture(undefined, false); await f.connect(); await f.client.enable(); await f.client.settled();
    expect(f.client.snapshot().problem).toBe("app_configuration"); expect(f.port.token).not.toHaveBeenCalled(); expect(f.port.requestPermission).not.toHaveBeenCalled(); expect(f.saved()).toBeUndefined();
  });
  it.each(["absent", "unconfigured", "disabled", "project"])("does not get a Google token for a %s desktop sender", async (mode) => {
    const f = fixture(savedRegistration());
    if (mode === "absent") f.bootstrap.nativePush = undefined;
    if (mode === "unconfigured") f.bootstrap.nativePush!.configured = false;
    if (mode === "disabled") f.bootstrap.nativePush!.available = false;
    if (mode === "project") f.bootstrap.nativePush!.projectId = "other-project";
    await f.connect(); expect(f.port.token).not.toHaveBeenCalled(); expect(f.gateway.registerNativePush).not.toHaveBeenCalled();
    // A sender not set up, and one set up that cannot send yet (no relay), are told apart.
    expect(f.client.snapshot().problem).toBe(mode === "absent" ? "unsupported" : mode === "project" ? "project_mismatch"
      : mode === "unconfigured" ? "desktop_configuration" : "desktop_unavailable");
  });
  it.each([true, false])("requests permission only on a press, with canAskAgain=%s", async (canAskAgain) => {
    const f = fixture(); f.port.permission.mockResolvedValue({ granted: false, canAskAgain }); f.port.requestPermission.mockResolvedValue({ granted: false, canAskAgain });
    await f.connect(); await f.client.enable(); await f.client.settled();
    expect(f.port.requestPermission).toHaveBeenCalledTimes(canAskAgain ? 1 : 0); expect(f.port.token).not.toHaveBeenCalled();
    expect(f.client.snapshot().problem).toBe(canAskAgain ? "permission" : "permission_blocked");
    f.client.setForeground(false); f.client.setForeground(true); await f.client.settled(); expect(f.port.requestPermission).toHaveBeenCalledTimes(canAskAgain ? 1 : 0);
  });
  it("deduplicates permission presses and permits stopping while consent is outstanding", async () => {
    const f = fixture(), permission = deferred<{ granted: boolean; canAskAgain: boolean }>();
    f.port.permission.mockResolvedValue({ granted: false, canAskAgain: true }); f.port.requestPermission.mockImplementation(() => permission.promise);
    await f.connect(); const enabling = f.client.enable(); await vi.waitFor(() => expect(f.port.requestPermission).toHaveBeenCalledOnce());
    await f.client.enable(); expect(f.port.requestPermission).toHaveBeenCalledOnce();
    await f.client.disable(); permission.resolve({ granted: true, canAskAgain: true }); await enabling; await f.client.settled();
    expect(f.saved()?.enabled).toBe(false); expect(f.gateway.registerNativePush).not.toHaveBeenCalled(); expect(f.port.token).not.toHaveBeenCalled();
  });
  it("stops after a late registration result and cannot revive consent", async () => {
    const f = fixture(), accepted = deferred<{ subscribed: true; registrationId: string }>(); f.gateway.registerNativePush.mockImplementation(() => accepted.promise);
    await f.connect(); await f.client.enable(); await vi.waitFor(() => expect(f.gateway.registerNativePush).toHaveBeenCalledOnce());
    await f.client.disable(); expect(f.saved()?.enabled).toBe(false); expect(f.saved()?.unregisterPending).toBe(true);
    expect(f.canPresent(data())).toBe(false); accepted.resolve({ subscribed: true, registrationId }); await f.client.settled();
    expect(f.gateway.unregisterNativePush).toHaveBeenCalledOnce(); expect(f.port.deleteToken).toHaveBeenCalled(); expect(f.saved()).toMatchObject({ enabled: false, unregisterPending: false });
    expect(f.saved()?.registration).toBeUndefined(); expect(f.client.snapshot().registered).toBe(false);
  });
  it("retries a persisted stop after a disconnect without registering again", async () => {
    const f = fixture({ ...savedRegistration(), enabled: false, unregisterPending: true });
    f.gateway.unregisterNativePush.mockRejectedValueOnce(new TypeError("offline")); await f.connect();
    expect(f.saved()?.unregisterPending).toBe(true); expect(f.client.snapshot().problem).toBe("transport"); expect(f.gateway.registerNativePush).not.toHaveBeenCalled();
    f.client.refresh(); await f.client.settled(); expect(f.saved()?.unregisterPending).toBe(false); expect(f.port.deleteToken).toHaveBeenCalledOnce();
  });
  it("removes the SDK token independently of an offline desktop after saving the stop", async () => {
    const f = fixture(savedRegistration()); await f.connect(); f.client.bind(undefined); f.client.bind(owner);
    await f.client.disable(); await f.client.settled();
    expect(f.port.autoInit).toHaveBeenCalledWith(false); expect(f.port.deleteToken).toHaveBeenCalledOnce(); expect(f.saved()).toMatchObject({ enabled: false, unregisterPending: true });
    expect(f.gateway.unregisterNativePush).not.toHaveBeenCalled(); expect(f.client.snapshot().connected).toBe(false);
  });
  it("rechecks a newly configured desktop without a new pairing or automatic permission prompt", async () => {
    const f = fixture(); f.bootstrap.nativePush!.available = false; await f.connect(); expect(f.client.snapshot().problem).toBe("desktop_unavailable");
    f.bootstrap.nativePush!.available = true; f.client.refresh(); await f.client.settled(); expect(f.client.snapshot().problem).toBeUndefined();
    await f.client.enable(); await f.client.settled(); expect(f.client.snapshot().registered).toBe(true); expect(f.port.requestPermission).not.toHaveBeenCalled();
  });
  it("rotates token and preference enrollment, refusing old notifications", async () => {
    const f = fixture(savedRegistration()), nextId = "d6c06261-c5f0-4b91-a321-f3c59f641d99"; await f.connect();
    f.gateway.registerNativePush.mockResolvedValue({ subscribed: true, registrationId: nextId }); f.token("fixture-new-registration-token"); await f.client.settled();
    expect(f.saved()?.registration).toMatchObject({ token: "fixture-new-registration-token", registrationId: nextId });
    await f.receive(); expect(f.client.snapshot().notice).toBe("foreign"); expect(f.gateway.nativePushEvent).not.toHaveBeenCalled();
    await f.client.preferences({ approval: false, input: true, turnCompleted: false }); await f.client.settled();
    expect(f.gateway.registerNativePush.mock.calls.at(-1)?.[0].notifications).toEqual({ approval: false, input: true, turnCompleted: false });
  });
  it("persists a registration candidate before HTTP and recovers a lost acknowledgement", async () => {
    const f = fixture(); f.gateway.registerNativePush.mockImplementationOnce(async () => { expect(f.saved()?.registration).toMatchObject({ token: "fixture-registration-token" }); throw new TypeError("lost acknowledgement"); });
    await f.connect(); await f.client.enable(); await f.client.settled(); expect(f.client.snapshot().registered).toBe(false); expect(f.saved()?.registration?.registrationId).toBeUndefined();
    await f.receive(); expect(f.saved()?.registration?.registrationId).toBe(registrationId); expect(f.client.snapshot().target).toEqual(event());
    expect(f.gateway.registerNativePush.mock.calls[1]).toEqual(f.gateway.registerNativePush.mock.calls[0]);
  });
  it("never falls back to a different server or paired device", async () => {
    const f = fixture(savedRegistration()); f.bootstrap.serverId = "852f61c0-e6b6-4c2e-a2cf-120c60802a42";
    await f.connect(); expect(f.client.snapshot().problem).toBe("other_pairing"); expect(f.gateway.registerNativePush).not.toHaveBeenCalled(); expect(f.port.token).not.toHaveBeenCalled();
    const g = fixture(savedRegistration()); await g.client.initialize(); g.client.bind({ ...owner, deviceId: "852f61c0-e6b6-4c2e-a2cf-120c60802a42" }); g.client.setForeground(true);
    g.client.attach(g.gateway, { ...owner, deviceId: "852f61c0-e6b6-4c2e-a2cf-120c60802a42" }); await g.client.settled();
    expect(g.client.snapshot().problem).toBe("other_pairing"); expect(g.gateway.bootstrap).not.toHaveBeenCalled(); expect(g.saved()?.owner).toEqual(owner);
  });
  it("preserves corrupt storage and re-arms listeners after an explicit reset", async () => {
    const raw = { ...savedRegistration(), privateKey: "not-a-valid-notification-record" }, f = fixture(raw); await f.connect();
    expect(f.client.snapshot().problem).toBe("storage"); expect(f.store.clear).not.toHaveBeenCalled(); expect(f.port.responses).toHaveBeenCalledOnce(); expect(f.gateway.registerNativePush).not.toHaveBeenCalled();
    await f.client.reset(); await f.client.settled(); await f.client.enable(); await f.client.settled();
    expect(f.store.clear).toHaveBeenCalledOnce(); expect(f.port.responses).toHaveBeenCalledOnce(); expect(f.client.snapshot().registered).toBe(true);
  });
  it("keeps consent off after an uncertain secure write instead of sending a token", async () => {
    const f = fixture(); await f.connect(); f.store.save.mockRejectedValueOnce(new Error("fixture storage failure"));
    await f.client.enable(); await f.client.settled(); expect(f.client.snapshot().problem).toBe("storage"); expect(f.port.token).not.toHaveBeenCalled(); expect(f.gateway.registerNativePush).not.toHaveBeenCalled();
  });
});
describe("notification opens across restart, expiry and ownership changes", () => {
  it("saves a cold response before clearing SDK state, rechecks only its owner and deduplicates taps", async () => {
    const f = fixture(savedRegistration()); f.lastResponse(response());
    f.port.clearResponse.mockImplementation((id) => { expect(id).toBe(response().identifier); expect(f.saved()?.pending ?? f.saved()?.handled[0]).toMatchObject({ eventId }); });
    await f.connect(); expect(f.client.snapshot().target).toEqual(event());
    await f.client.opened(eventId); expect(f.saved()?.pending).toBeUndefined(); expect(f.saved()?.handled).toHaveLength(1);
    const reads = f.gateway.nativePushEvent.mock.calls.length; await f.receive(); expect(f.gateway.nativePushEvent).toHaveBeenCalledTimes(reads); expect(f.client.snapshot().target).toBeUndefined();
  });
  it("retains a notification offline and restores its original target after a new instance", async () => {
    const f = fixture(savedRegistration()); await f.client.initialize(); f.client.bind(owner); await f.receive();
    expect(f.saved()?.pending?.eventId).toBe(eventId); expect(f.gateway.nativePushEvent).not.toHaveBeenCalled();
    const restored = fixture(f.saved()); await restored.connect(); expect(restored.client.snapshot().target).toEqual(event());
    expect(restored.gateway.nativePushEvent).toHaveBeenCalledExactlyOnceWith(eventId);
  });
  it("keeps the SDK response when saving its original intent fails", async () => {
    const f = fixture(savedRegistration()); await f.connect(); f.store.save.mockRejectedValueOnce(new Error("fixture")); await f.receive();
    expect(f.last()?.identifier).toBe(response().identifier); expect(f.port.clearResponse).not.toHaveBeenCalled(); expect(f.client.snapshot().problem).toBe("storage");
  });
  it.each(["expired", "foreign", "action", "malformed"])("rejects a %s response without an event request", async (kind) => {
    const f = fixture(savedRegistration()); await f.connect();
    const r = response(); if (kind === "expired") r.data = { ...data(), expiresAtUnixMs: String(now) };
    if (kind === "foreign") r.data = { ...data(), registrationId: owner.deviceId };
    if (kind === "action") r.defaultAction = false;
    if (kind === "malformed") r.data = { ...data(), eventId: "../../rpc", url: "https://other.ts.net", action: "approve" };
    await f.receive(r); expect(f.gateway.nativePushEvent).not.toHaveBeenCalled(); expect(f.client.snapshot().target).toBeUndefined(); expect(f.client.snapshot().notice).toBe(kind === "action" || kind === "malformed" ? "invalid" : kind);
  });
  it("ignores extra URL and operation fields rather than treating them as destinations", async () => {
    const f = fixture(savedRegistration()); await f.connect(); await f.receive({ ...response(), data: { ...data(), url: "https://evil.example", sessionId: "elsewhere", action: "approve" } });
    expect(f.gateway.nativePushEvent).toHaveBeenCalledExactlyOnceWith(eventId); expect(f.client.snapshot().target?.sessionId).toBe("session");
    expect(f.saved()?.pending).not.toHaveProperty("url");
  });
  it("rejects a withdrawn event and preserves transient failures for explicit retry", async () => {
    const f = fixture(savedRegistration()); await f.connect(); f.gateway.nativePushEvent.mockRejectedValueOnce(new TypeError("offline")); await f.receive();
    expect(f.saved()?.pending?.eventId).toBe(eventId); expect(f.client.snapshot().problem).toBe("transport");
    f.gateway.nativePushEvent.mockRejectedValueOnce(new GatewayError(404, "notification_unavailable", "withdrawn")); f.client.refresh(); await f.client.settled();
    expect(f.client.snapshot().notice).toBe("unavailable"); expect(f.saved()?.pending).toBeUndefined();
  });
  it("treats a malformed HTTP target as a refused hint rather than retrying it forever", async () => {
    const f = fixture(savedRegistration()); await f.connect(); f.gateway.nativePushEvent.mockResolvedValueOnce({ ...event(), eventId: owner.deviceId }); await f.receive();
    expect(f.client.snapshot().notice).toBe("invalid"); expect(f.client.snapshot().target).toBeUndefined(); expect(f.saved()?.pending).toBeUndefined();
    const reads = f.gateway.nativePushEvent.mock.calls.length; f.client.refresh(); await f.client.settled(); expect(f.gateway.nativePushEvent).toHaveBeenCalledTimes(reads);
  });
  it("discards replies after backgrounding, then performs a fresh lookup on resume", async () => {
    const f = fixture(savedRegistration()), pending = deferred<ReturnType<typeof event>>(); await f.connect(); f.gateway.nativePushEvent.mockImplementationOnce(() => pending.promise);
    const receiving = f.client.receive(response()); await vi.waitFor(() => expect(f.gateway.nativePushEvent).toHaveBeenCalledOnce());
    f.client.setForeground(false); pending.resolve(event()); await receiving; await f.client.settled(); expect(f.client.snapshot().target).toBeUndefined(); expect(f.saved()?.pending).toBeDefined();
    f.client.setForeground(true); await f.client.settled(); expect(f.gateway.nativePushEvent).toHaveBeenCalledTimes(2); expect(f.client.snapshot().target).toEqual(event());
  });
  it("cannot let an older lookup erase a newer clicked notification", async () => {
    const f = fixture(savedRegistration()), pending = deferred<ReturnType<typeof event>>(); await f.connect(); f.gateway.nativePushEvent.mockImplementationOnce(() => pending.promise);
    await f.client.receive(response()); await vi.waitFor(() => expect(f.gateway.nativePushEvent).toHaveBeenCalledOnce());
    const next = "077365b7-d4bd-4c72-a3a9-22b5826bdd4c"; f.gateway.nativePushEvent.mockImplementation(async () => ({ ...event(), eventId: next }));
    await f.client.receive({ ...response(), identifier: "newer", data: { ...data(), eventId: next } }); pending.resolve(event()); await f.client.settled();
    expect(f.client.snapshot().target?.eventId).toBe(next); await f.client.opened(eventId); expect(f.saved()?.pending?.eventId).toBe(next);
  });
  it("forgets original notification ownership before a late callback can save it again", async () => {
    const f = fixture(savedRegistration()), late = deferred<ReturnType<typeof event>>(); await f.connect(); f.gateway.nativePushEvent.mockImplementationOnce(() => late.promise);
    await f.client.receive(response()); await vi.waitFor(() => expect(f.gateway.nativePushEvent).toHaveBeenCalledOnce());
    const forgetting = f.client.forget(); late.resolve(event()); await forgetting; await f.client.settled();
    expect(f.saved()).toBeUndefined(); expect(f.client.snapshot().target).toBeUndefined(); expect(f.gateway.unregisterNativePush).toHaveBeenCalledOnce();
    await f.receive(); expect(f.saved()).toBeUndefined(); expect(f.canPresent(data())).toBe(false);
  });
  it("refuses mismatched HTTP targets and checks fresh request ownership without operating", () => {
    const hint = notificationHint(data())!;
    expect(notificationHint({ ...data(), expiresAtUnixMs: "1e13" })).toBeUndefined(); expect(notificationHint({ ...data(), registrationId: "a" })).toBeUndefined();
    expect(() => notificationEvent({ ...event(), eventId: owner.deviceId }, hint, now)).toThrow(); expect(() => notificationEvent({ ...event(), expiresAtUnixMs: now + 999 }, hint, now)).toThrow();
    const state = { catalog: { sessions: [{ sessionId: "session" }] }, service: { connected: true }, pending: [] } as any;
    expect(currentNotificationTarget(event(), state, now)).toBe(true); expect(currentNotificationTarget(event(), state, now + 300000)).toBe(false);
    const decision = { ...event(), kind: "approval" as const, requestId: owner.deviceId };
    expect(currentNotificationTarget(decision, state, now)).toBe(false);
    state.pending = [{ kind: "approval", requestId: owner.deviceId, request: { sessionId: "session", turnId: "turn" } }];
    expect(currentNotificationTarget(decision, state, now)).toBe(true); state.pending[0].request.turnId = "other"; expect(currentNotificationTarget(decision, state, now)).toBe(false);
    expect(() => readNotificationRecord({ ...savedRegistration(), owner: { ...owner, origin: "http://evil.example" } })).toThrow();
  });
});
