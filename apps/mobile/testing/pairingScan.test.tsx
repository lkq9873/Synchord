import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const sdk = vi.hoisted(() => ({ get: vi.fn(), ask: vi.fn(), save: vi.fn(), relay: vi.fn(), preview: undefined as any }));
vi.mock("expo-camera", () => ({ Camera: { getCameraPermissionsAsync: sdk.get, requestCameraPermissionsAsync: sdk.ask },
  CameraView: (props: any) => { sdk.preview = props; return <div aria-label={props.accessibilityLabel} />; },
}));
vi.mock("../src/client/secureStore", () => ({ pairingStore: { save: sdk.save } }));
vi.mock("../src/client/relayCrypto", () => ({ expoRelayCrypto: () => "expo-relay-crypto" }));
vi.mock("../src/client/pairing", async (original) => ({ ...await original<typeof import("../src/client/pairing")>(), pairThroughRelay: sdk.relay }));
import { PairingScreen } from "../src/ui/PairingScreen";
import { Language } from "../src/ui/strings";
import { Linking, simulateAppState } from "./nativeFixture";
(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
const granted = { granted: true, canAskAgain: true, status: "granted", expires: "never" };
const denied = { ...granted, granted: false, status: "denied" };
const url = "https://pc.tailnet.ts.net/phone/#pair=ABCDEFGHJKMN";
const paired = { protocolVersion: 1, serverId: "11111111-1111-4111-8111-111111111111", token: "A".repeat(43),
  device: { id: "22222222-2222-4222-8222-222222222222", name: "Android phone" } };
beforeEach(() => { simulateAppState("active"); sdk.get.mockResolvedValue(granted); sdk.ask.mockResolvedValue(granted); sdk.save.mockResolvedValue(undefined); vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(paired)))); });
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); vi.resetAllMocks(); vi.restoreAllMocks(); vi.unstubAllGlobals(); sdk.preview = undefined; simulateAppState("active"); });
async function mount() {
  const done = vi.fn(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<Language.Provider value="zh-Hans"><PairingScreen onPaired={done} /></Language.Provider>));
  return done;
}
function button(label: string): HTMLButtonElement { const item = host.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`); if (!item) throw new Error(`Button missing: ${label}`); return item; }
async function press(label: string) { await act(async () => button(label).click()); }
const value = (label: string) => (host.querySelector(`[aria-label="${label}"]`) as HTMLInputElement).value;
const camera = () => host.querySelector('[aria-label="配对扫码相机"]');
const frame = (data = url, type = "qr") => ({ type, data });

describe("native QR pairing controls (mock camera, no physical scanning)", () => {
  it("opens only on a press, fills a single validated desktop and pairs only after confirmation", async () => {
    const done = await mount(); expect(sdk.get).not.toHaveBeenCalled(); expect(sdk.ask).not.toHaveBeenCalled(); expect(camera()).toBeNull();
    await press("扫描电脑上的二维码"); expect(camera()).not.toBeNull(); expect(sdk.preview.barcodeScannerSettings).toEqual({ barcodeTypes: ["qr"] }); expect(sdk.preview.mute).toBe(true);
    const original = sdk.preview;
    await act(async () => { original.onBarcodeScanned(frame()); original.onBarcodeScanned(frame("https://other.tailnet.ts.net/phone/#pair=ABCDEFGHJKMN")); });
    expect(camera()).toBeNull(); expect(value("电脑地址")).toBe("https://pc.tailnet.ts.net"); expect(value("配对码")).toBe("ABCD-EFGH-JKMN"); expect(fetch).not.toHaveBeenCalled(); expect(sdk.save).not.toHaveBeenCalled();
    await press("与这台电脑配对");
    expect(fetch).toHaveBeenCalledTimes(1); const [endpoint, init] = vi.mocked(fetch).mock.calls[0];
    expect(endpoint).toBe("https://pc.tailnet.ts.net/phone/api/v1/pair"); expect(new Headers(init?.headers).get("Origin")).toBe("https://pc.tailnet.ts.net");
    expect(JSON.parse(String(init?.body))).toEqual({ code: "ABCDEFGHJKMN", name: "Android phone" }); expect(sdk.save).toHaveBeenCalledTimes(1); expect(done).toHaveBeenCalledTimes(1);
  });
  it("requests camera permission explicitly, coalesces presses and preserves manual pairing after refusal", async () => {
    sdk.get.mockResolvedValue(denied); let resolve!: () => void; sdk.ask.mockReturnValue(new Promise<void>((done) => { resolve = done; }));
    await mount(); await press("扫描电脑上的二维码"); expect(camera()).toBeNull(); expect(sdk.ask).not.toHaveBeenCalled();
    await act(async () => { button("允许相机扫码").click(); button("允许相机扫码").click(); }); expect(sdk.ask).toHaveBeenCalledTimes(1);
    await act(async () => resolve()); expect(camera()).toBeNull(); await press("取消扫码"); expect(host.querySelector('[role="dialog"]')).toBeNull(); expect(value("电脑地址")).toBe(""); expect(fetch).not.toHaveBeenCalled();
  });
  it("refreshes denied permissions after returning from system settings", async () => {
    sdk.get.mockResolvedValue({ ...denied, canAskAgain: false }); const open = vi.spyOn(Linking, "openSettings").mockResolvedValue(undefined);
    await mount(); await press("扫描电脑上的二维码"); await press("打开应用权限设置"); expect(open).toHaveBeenCalledTimes(1); expect(sdk.ask).not.toHaveBeenCalled();
    await act(async () => simulateAppState("background")); sdk.get.mockResolvedValue(granted); await act(async () => simulateAppState("active")); expect(camera()).not.toBeNull();
  });
  it("unmounts the background camera and refuses old frames after resume or cancellation", async () => {
    await mount(); await press("扫描电脑上的二维码"); const old = sdk.preview;
    await act(async () => { simulateAppState("background"); old.onBarcodeScanned(frame()); }); expect(camera()).toBeNull();
    await act(async () => simulateAppState("active")); const resumed = sdk.preview;
    await act(async () => old.onBarcodeScanned(frame())); expect(camera()).not.toBeNull(); expect(value("电脑地址")).toBe("");
    await press("取消扫码"); await act(async () => resumed.onBarcodeScanned(frame())); expect(value("电脑地址")).toBe(""); expect(fetch).not.toHaveBeenCalled();
  });
  it("does not publish a permission read from an earlier cancelled scanner", async () => {
    let resolve!: (permission: unknown) => void; sdk.get.mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    await mount(); await press("扫描电脑上的二维码"); await press("取消扫码"); sdk.get.mockResolvedValue(denied); await press("扫描电脑上的二维码");
    await act(async () => resolve(granted)); expect(camera()).toBeNull(); expect(button("允许相机扫码")).toBeDefined(); expect(fetch).not.toHaveBeenCalled();
  });
  it.each(["https://public.example/phone/#pair=ABCDEFGHJKMN", "http://pc.tailnet.ts.net/phone/#pair=ABCDEFGHJKMN", "https://user@pc.tailnet.ts.net/phone/#pair=ABCDEFGHJKMN", "https://pc.tailnet.ts.net/phone/?pair=ABCDEFGHJKMN", "https://pc.tailnet.ts.net/phone/#pair=BAD", "https://pc.tailnet.ts.net/other/#pair=ABCDEFGHJKMN"])("rejects an unsafe/unrelated QR without a network request (%s)", async (unsafe) => {
    await mount(); await press("扫描电脑上的二维码"); const old = sdk.preview;
    await act(async () => old.onBarcodeScanned(frame(unsafe))); expect(camera()).toBeNull(); expect(host.textContent).toContain("不是有效的 Synchord"); expect(value("电脑地址")).toBe(""); expect(fetch).not.toHaveBeenCalled();
    await press("重新扫码"); const fresh = sdk.preview; await act(async () => old.onBarcodeScanned(frame())); expect(camera()).not.toBeNull();
    await act(async () => fresh.onBarcodeScanned(frame())); expect(value("电脑地址")).toBe("https://pc.tailnet.ts.net"); expect(fetch).not.toHaveBeenCalled();
  });
  it("offers an explicit retry after a camera mount failure and ignores a late camera error", async () => {
    await mount(); await press("扫描电脑上的二维码"); const old = sdk.preview;
    await act(async () => old.onMountError({ message: "native failure" })); expect(camera()).toBeNull(); expect(host.textContent).toContain("相机未能启动");
    await press("重新扫码"); await act(async () => old.onMountError({ message: "late error" })); expect(camera()).not.toBeNull();
  });
  it("coalesces confirmation presses into one pairing request and one secure save", async () => {
    const done = await mount(); await press("扫描电脑上的二维码"); await act(async () => sdk.preview.onBarcodeScanned(frame()));
    let resolve!: (response: Response) => void; vi.mocked(fetch).mockReturnValue(new Promise((finish) => { resolve = finish; }));
    await act(async () => { button("与这台电脑配对").click(); button("与这台电脑配对").click(); }); expect(fetch).toHaveBeenCalledTimes(1);
    await act(async () => resolve(new Response(JSON.stringify(paired)))); expect(done).toHaveBeenCalledTimes(1); expect(sdk.save).toHaveBeenCalledTimes(1);
  });
  it("pairs through the relay from a relay's QR code, with its room and key, and without the network", async () => {
    const room = "Rm4kQ2pX9vLs7TzW1yBn8cHdqZ0aJ3eF", key = "k".repeat(43), relay = "https://synchord-relay.example.workers.dev";
    const device = { version: 2, origin: relay, relay: { room, key }, token: "A".repeat(43), deviceId: paired.device.id, serverId: paired.serverId, name: "Android phone" };
    sdk.relay.mockResolvedValue(device);
    const done = await mount(); await press("扫描电脑上的二维码");
    await act(async () => sdk.preview.onBarcodeScanned(frame(`${relay}/pair#room=${room}&key=${key}&pair=ABCDEFGHJKMN`)));
    expect(value("电脑地址")).toBe(relay); expect(value("配对码")).toBe("ABCD-EFGH-JKMN"); expect(host.textContent).toContain("经中继连接");
    await press("与这台电脑配对");
    expect(sdk.relay).toHaveBeenCalledWith({ relay, room, key, code: "ABCDEFGHJKMN" }, "Android phone", "expo-relay-crypto");
    expect(fetch).not.toHaveBeenCalled(); expect(sdk.save).toHaveBeenCalledWith(device); expect(done).toHaveBeenCalledWith(device);
  });
});
