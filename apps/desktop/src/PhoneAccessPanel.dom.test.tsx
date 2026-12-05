// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import type { PhoneLocalStatus } from "./phoneContract";

const host = vi.hoisted(() => ({
  status: vi.fn(), configure: vi.fn(), create: vi.fn(), cancel: vi.fn(), revoke: vi.fn(),
  prepareFcm: vi.fn(), confirmFcm: vi.fn(), cancelFcm: vi.fn(), removeFcm: vi.fn(), setUpRelay: vi.fn(), removeRelay: vi.fn(),
  listener: undefined as ((status: unknown) => void) | undefined,
}));
vi.mock("./phoneHost", () => ({
  phoneGetStatus: host.status,
  phoneConfigure: host.configure,
  phoneCreatePairingCode: host.create,
  phoneCancelPairingCode: host.cancel,
  phoneRevokeDevice: host.revoke,
  phonePrepareFcmSender: host.prepareFcm,
  phoneConfirmFcmSender: host.confirmFcm,
  phoneCancelFcmSender: host.cancelFcm,
  phoneRemoveFcmSender: host.removeFcm,
  phoneSetUpRelay: host.setUpRelay,
  phoneRemoveRelay: host.removeRelay,
  onPhoneStatus: async (handler: (status: unknown) => void) => { host.listener = handler; return () => { host.listener = undefined; }; },
}));

import { PhoneAccessPanel } from "./PhoneAccessPanel";

afterEach(() => { cleanup(); vi.clearAllMocks(); });

const ORIGIN = "https://pc.tail1234.ts.net";
const RELAY = "https://synchord-relay.example.workers.dev";
const relay = { available: true, url: RELAY, state: "connected" } as const;
const relayLink = `${RELAY}/pair#room=${"r".repeat(32)}&key=${"k".repeat(43)}&pair=K7QM2X9TR4WD`;
const phone = { id: "6f1c2e2a-1b7c-4d5e-9f00-0a1b2c3d4e5f", name: "iPhone", createdAtUnixMs: Date.UTC(2026, 9, 6), lastSeenAtUnixMs: Date.now() - 120_000, pushSubscribed: true };
const status = (overrides: Partial<PhoneLocalStatus> = {}): PhoneLocalStatus => ({
  enabled: true, listening: true, port: 8787, publicOrigin: ORIGIN, pageUrl: `${ORIGIN}/phone/`, serverId: "srv", connected: true,
  features: ["pairing", "sessions"], tailscale: { state: "unknown", serveConfigured: null }, relay: { available: true, url: null, state: "stopped" }, devices: [], ...overrides,
});

function show(initial: PhoneLocalStatus, locale: "en" | "zh-Hans" = "en") {
  host.status.mockResolvedValue(initial);
  render(<LocaleProvider locale={locale}><PhoneAccessPanel /></LocaleProvider>);
}

describe("Settings, then Phone", () => {
  it("explains Firebase, reviews only the project, and saves only on the user's confirmation", async () => {
    const before = status({ nativePushSetup: { available: true, stored: false }, nativePush: { provider: "fcm", configured: false, available: false } });
    show(before); host.prepareFcm.mockResolvedValue({ importId: "fixture-import-id", projectId: "synchord-fixture", replacing: false, expiresAtUnixMs: Date.now() + 300000 });
    const choose = await screen.findByRole("button", { name: "Choose service-account JSON" });
    expect(screen.getByText(/through Firebase even when the app is closed/)).toBeTruthy(); expect(host.prepareFcm).not.toHaveBeenCalled();
    fireEvent.click(choose); expect(await screen.findByText(/Use Firebase project synchord-fixture/)).toBeTruthy();
    expect(host.confirmFcm).not.toHaveBeenCalled(); expect(screen.queryByRole("textbox", { name: /private key/i })).toBeNull();
    const after = status({ nativePushSetup: { available: true, stored: true }, nativePush: { provider: "fcm", configured: true, available: true, projectId: "synchord-fixture" } });
    host.confirmFcm.mockResolvedValue(after); fireEvent.click(screen.getByRole("button", { name: "Use this project" }));
    expect(await screen.findByText(/Configured for synchord-fixture/)).toBeTruthy(); expect(host.confirmFcm).toHaveBeenCalledWith("fixture-import-id");
    expect(screen.getByText(/delivery is not verified here/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Remove setup" })); expect(host.removeFcm).not.toHaveBeenCalled();
    host.removeFcm.mockResolvedValue(before); fireEvent.click(screen.getByRole("button", { name: "Remove from this computer" }));
    expect(await screen.findByText("Firebase is not configured on this computer.")).toBeTruthy(); expect(host.removeFcm).toHaveBeenCalledTimes(1);
  });
  it("cancels a replacement review and permits explicit removal of unreadable saved state", async () => {
    show(status({ nativePushSetup: { available: true, stored: true }, nativePush: { provider: "fcm", configured: true, available: true, projectId: "former-project" } }));
    host.prepareFcm.mockResolvedValue({ importId: "replacement-id", projectId: "next-project", replacing: true, expiresAtUnixMs: Date.now() + 300000 });
    host.cancelFcm.mockResolvedValue({ cancelled: true });
    fireEvent.click(await screen.findByRole("button", { name: "Choose service-account JSON" }));
    expect(await screen.findByText(/Replacing it stops the old setup/)).toBeTruthy(); fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Use this project" })).toBeNull()); expect(host.cancelFcm).toHaveBeenCalledWith("replacement-id"); expect(host.confirmFcm).not.toHaveBeenCalled();
    await act(async () => host.listener?.(status({ nativePushSetup: { available: false, stored: true, reason: "Unreadable fixture state" } })));
    expect((screen.getByRole("button", { name: "Choose service-account JSON" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Reset Firebase setup" }) as HTMLButtonElement).disabled).toBe(false);
    // An initial failed commit may have no known saved sender. It still needs
    // a repair action before the host can accept another import.
    await act(async () => host.listener?.(status({ nativePushSetup: { available: false, stored: false, reason: "Failed fixture write" } })));
    host.removeFcm.mockResolvedValue(status({ nativePushSetup: { available: true, stored: false } }));
    fireEvent.click(screen.getByRole("button", { name: "Reset Firebase setup" }));
    fireEvent.click(screen.getByRole("button", { name: "Remove from this computer" }));
    await waitFor(() => expect((screen.getByRole("button", { name: "Choose service-account JSON" }) as HTMLButtonElement).disabled).toBe(false));
  });
  it("expires a review and cancels its host-held candidate when settings close", async () => {
    show(status({ nativePushSetup: { available: true, stored: false } }));
    host.prepareFcm.mockResolvedValue({ importId: "expired-id", projectId: "fixture-project", replacing: false, expiresAtUnixMs: Date.now() - 1 });
    host.cancelFcm.mockResolvedValue({ cancelled: true });
    fireEvent.click(await screen.findByRole("button", { name: "Choose service-account JSON" }));
    expect(await screen.findByText(/This import has expired/)).toBeTruthy(); expect((screen.getByRole("button", { name: "Use this project" }) as HTMLButtonElement).disabled).toBe(true);
    cleanup(); expect(host.cancelFcm).toHaveBeenCalledWith("expired-id"); expect(host.confirmFcm).not.toHaveBeenCalled();
  });
  it("releases a late chooser result after settings have already closed", async () => {
    show(status({ nativePushSetup: { available: true, stored: false } }));
    let finish!: (value: unknown) => void;
    host.prepareFcm.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; })); host.cancelFcm.mockResolvedValue({ cancelled: true });
    fireEvent.click(await screen.findByRole("button", { name: "Choose service-account JSON" })); cleanup();
    await act(async () => finish({ importId: "late-chooser", projectId: "fixture-project", replacing: false, expiresAtUnixMs: Date.now() + 300000 }));
    expect(host.cancelFcm).toHaveBeenCalledWith("late-chooser"); expect(host.confirmFcm).not.toHaveBeenCalled();
  });
  // The code was at the bottom, a scroll away each time.
  it("puts pairing and the paired phones ahead of what is set up once, and offers no Tailscale", async () => {
    show(status({ relay, nativePushSetup: { available: true, stored: false } }));
    await screen.findByRole("heading", { name: "Relay" });
    // Tailscale is another program to install, and they had removed it; the relay is the way.
    expect(screen.getAllByRole("heading", { level: 3 }).map((heading) => heading.textContent)).toEqual(["Pair a phone", "Paired phones", "Relay", "Android notifications"]);
    expect(screen.queryByText(/Tailscale/)).toBeNull();
  });
  it("turns phone access on, and asks for the relay before a code", async () => {
    show(status({ enabled: false, listening: false, publicOrigin: null, pageUrl: null }));
    host.configure.mockImplementation(async (change: Partial<PhoneLocalStatus>) => status({ publicOrigin: null, pageUrl: null, ...change }));
    fireEvent.click(await screen.findByRole("checkbox", { name: "Let paired phones connect" }));
    await waitFor(() => expect(host.configure).toHaveBeenCalledWith({ enabled: true }));
    expect(await screen.findByText("Listening on this computer only, at 127.0.0.1:8787.")).toBeTruthy();
    expect(screen.getByText("Connect your relay below first.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Show a pairing code" })).toBeNull();
    // A Tailscale address saved before pairs nothing here: the relay does.
    await act(async () => host.listener?.(status()));
    expect(screen.getByText("Connect your relay below first.")).toBeTruthy();
  });

  it("shows a pairing code with its QR link until a phone uses it", async () => {
    show(status({ relay }));
    host.create.mockResolvedValue({ code: "K7QM2X9TR4WD", expiresAtUnixMs: Date.now() + 300_000, url: relayLink, relayUrl: relayLink });
    fireEvent.click(await screen.findByRole("button", { name: "Show a pairing code" }));
    expect(await screen.findByText("K7QM-2X9T-R4WD")).toBeTruthy();
    expect(screen.getByRole("img", { name: "QR code of the pairing link" }).querySelector("path")?.getAttribute("d")).toMatch(/^M4 4h1v1h-1z/);
    expect(screen.getByRole("timer").textContent).toMatch(/^[45]:\d\d left$/);

    // The phone pairs: the gateway reports it, and the code goes.
    await act(async () => host.listener?.(status({ relay, devices: [phone] })));
    expect(screen.queryByText("K7QM-2X9T-R4WD")).toBeNull();
    expect(screen.getByText("iPhone is paired.")).toBeTruthy();
    const row = screen.getByText("iPhone").closest("li")!;
    expect(within(row).getByText(/paired .*2026 · last seen 2 min\. ago · notifications on/)).toBeTruthy();

    host.revoke.mockResolvedValue(status({ relay }));
    fireEvent.click(within(row).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(host.revoke).toHaveBeenCalledWith(phone.id));
    expect(await screen.findByText("No phone is paired.")).toBeTruthy();
  });

  it("says in the host's words why phones are not notified, and its last trouble notifying one", async () => {
    show(status({ devices: [phone], push: { available: false, reason: "Secure Web Push storage is unavailable." } }));
    expect(await screen.findByText("This computer cannot send notifications to phones: Secure Web Push storage is unavailable.")).toBeTruthy();
    await act(async () => host.listener?.(status({ devices: [phone], push: { available: true, applicationServerKey: "K", lastError: "The Web Push provider rejected a request (403). Re-subscribe on the phone." } })));
    expect(screen.queryByText(/cannot send notifications/)).toBeNull();
    expect(screen.getByText("Trouble sending a notification: The Web Push provider rejected a request (403). Re-subscribe on the phone.")).toBeTruthy();
    // Off, or without its address yet: nothing is amiss with notifications, they are just not set up.
    await act(async () => host.listener?.(status({ enabled: false, listening: false, push: { available: false, reason: "Enable the phone gateway to initialize Web Push." } })));
    expect(screen.queryByText(/cannot send notifications/)).toBeNull();
  });

  it("says in the reader's language why Android notifications cannot be sent yet", async () => {
    show(status({ publicOrigin: null, pageUrl: null, nativePushSetup: { available: true, stored: true },
      nativePush: { provider: "fcm", configured: true, available: false, projectId: "synchord-fixture", reason: "Turn on phone access and connect the relay first." } }), "zh-Hans");
    expect(await screen.findByText("请先打开电脑上的「允许已配对的手机连接」，并连上中继。")).toBeTruthy();
    expect(screen.queryByText(/Turn on phone access/)).toBeNull();
  });

  it("says when there is no desktop host to ask", async () => {
    host.status.mockRejectedValue(new Error("No desktop host"));
    render(<LocaleProvider locale="en"><PhoneAccessPanel /></LocaleProvider>);
    expect(await screen.findByText("Only Synchord's desktop app offers phone access.")).toBeTruthy();
  });
});

describe("the relay in phone settings", () => {
  it("connects a relay by its https address, checked before it is sent, pairs by it alone, and removes it", async () => {
    show(status({ publicOrigin: null, pageUrl: null }));
    expect(await screen.findByText("Connect your relay below first.")).toBeTruthy();
    const field = screen.getByLabelText("Relay address");
    fireEvent.change(field, { target: { value: "http://relay.example.dev" } });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    expect(screen.getByText("Use the relay's https address, without a path.")).toBeTruthy();
    expect(host.setUpRelay).not.toHaveBeenCalled();
    host.setUpRelay.mockResolvedValue(status({ publicOrigin: null, pageUrl: null, relay }));
    fireEvent.change(field, { target: { value: ` ${RELAY}/ ` } });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    expect(await screen.findByText("Connected to the relay at synchord-relay.example.workers.dev.")).toBeTruthy();
    expect(host.setUpRelay).toHaveBeenCalledWith(RELAY, undefined);
    // With the relay alone, a code pairs by it, and there is no way to choose.
    host.create.mockResolvedValue({ code: "K7QM2X9TR4WD", expiresAtUnixMs: Date.now() + 272_000, url: relayLink, relayUrl: relayLink });
    fireEvent.click(screen.getByRole("button", { name: "Show a pairing code" }));
    expect(await screen.findByText("Scan it in Synchord's Android app. It works once, within five minutes.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Through Tailscale" })).toBeNull();
    host.removeRelay.mockResolvedValue(status({ publicOrigin: null, pageUrl: null }));
    fireEvent.click(screen.getByRole("button", { name: "Remove relay" }));
    expect(await screen.findByLabelText("Relay address")).toBeTruthy();
    expect(host.removeRelay).toHaveBeenCalled();
    // A relay deployed with a deployment key: it goes with the address, and the field is emptied.
    fireEvent.change(screen.getByLabelText("Relay address"), { target: { value: RELAY } });
    const claim = screen.getByLabelText("Deployment key (if the relay has one)") as HTMLInputElement;
    expect(claim.type).toBe("password");
    fireEvent.change(claim, { target: { value: ` ${"c".repeat(43)} ` } });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("Connected to the relay at synchord-relay.example.workers.dev.");
    expect(host.setUpRelay).toHaveBeenLastCalledWith(RELAY, "c".repeat(43));
  });

  // A room set up again without the deployment key was refused,
  // and the panel said only that the relay could not be reached.
  it("says a relay wants its deployment key, and takes it for the relay already set up", async () => {
    show(status({ publicOrigin: null, pageUrl: null, relay: { available: true, url: RELAY, state: "offline", detail: "relay_claim_required" } }));
    expect(await screen.findByText("This relay requires a deployment key: enter its CLAIM_SECRET below, then connect again.")).toBeTruthy();
    const claim = screen.getByLabelText("Deployment key (if the relay has one)") as HTMLInputElement;
    expect(claim.type).toBe("password");
    host.setUpRelay.mockResolvedValue(status({ publicOrigin: null, pageUrl: null, relay }));
    fireEvent.change(claim, { target: { value: ` ${"c".repeat(43)} ` } });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    expect(await screen.findByText("Connected to the relay at synchord-relay.example.workers.dev.")).toBeTruthy();
    expect(host.setUpRelay).toHaveBeenLastCalledWith(RELAY, "c".repeat(43));
  });

  it("pairs by the relay even where a Tailscale address was saved before", async () => {
    show(status({ relay }));
    host.create.mockResolvedValue({ code: "K7QM2X9TR4WD", expiresAtUnixMs: Date.now() + 272_000, url: `${ORIGIN}/phone/#pair=K7QM2X9TR4WD`, relayUrl: relayLink });
    fireEvent.click(await screen.findByRole("button", { name: "Show a pairing code" }));
    expect(await screen.findByText("Scan it in Synchord's Android app. It works once, within five minutes.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Through Tailscale" })).toBeNull();
    expect(screen.queryByText(/pc\.tail1234\.ts\.net/)).toBeNull();
  });
});
