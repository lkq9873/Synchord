import { describe, expect, it, vi } from "vitest";
import { desktopOrigin, gatewayUrl, pairingLink, pinnedFetch } from "../../../../packages/phone-client/nativeAuthority";
import { connectDesktop, pairDesktop, readPairing, type NativePairing } from "../../../../packages/phone-client/nativePairing";
import { CommandId, Gateway } from "../../../../packages/phone-client/gateway";

const origin = "https://computer.tail-test.ts.net";
const device: NativePairing = { version: 1, origin, token: "a".repeat(43), name: "Android",
  deviceId: "c6211950-e965-49e7-b5e8-451be2a25927", serverId: "62e83655-0d6d-4782-83a7-00cf11bdbda6" };
const response = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status });

describe("the native phone's paired authority", () => {
  it("accepts a Tailscale origin and a desktop fragment link, without contacting it", () => {
    expect(desktopOrigin(`${origin}/`)).toBe(origin);
    expect(desktopOrigin(`${origin}:8443`)).toBe(`${origin}:8443`);
    expect(pairingLink(`${origin}/phone/#pair=ABCD-EFGH-JKMN`)).toEqual({ origin, code: "ABCDEFGHJKMN" });
    for (const invalid of ["http://computer.tail-test.ts.net", "https://ts.net", "https://computer.ts.net.evil.org",
      "https://user:password@computer.tail-test.ts.net", `${origin}/phone`, `${origin}?token=a`, `${origin}#pair=a`]) {
      expect(() => desktopOrigin(invalid)).toThrow();
    }
    expect(() => pairingLink(`${origin}/phone/?pair=ABCDEFGHJKMN`)).toThrow();
    expect(() => pairingLink(`${origin}/other/#pair=ABCDEFGHJKMN`)).toThrow();
  });

  it("pins HTTP authority, supplies the exact Origin, and rejects path escape and redirects", async () => {
    const request = vi.fn<typeof fetch>(async () => response({ ok: true }));
    const native = pinnedFetch(origin, request);
    await native("/phone/api/v1/rpc", { method: "POST", headers: { Authorization: "Bearer test" }, body: "{}" });
    const [url, init] = request.mock.calls[0];
    expect(url).toBe(`${origin}/phone/api/v1/rpc`);
    expect(new Headers(init?.headers).get("Origin")).toBe(origin);
    expect(new Headers(init?.headers).get("Authorization")).toBe("Bearer test");
    expect(init?.redirect).toBe("error");
    for (const path of ["https://evil.org/phone/api/v1/rpc", "//evil.org/rpc", "/phone/api/v1/../rpc", "/phone/api/v1/rpc?next=evil", "/phone/api/v1/rpc#secret"]) {
      expect(() => gatewayUrl(origin, path)).toThrow();
    }
    await expect(pinnedFetch(origin, async () => response({}, 302))("/phone/api/v1/rpc")).rejects.toThrow(/redirect/);
    const wrong = response({});
    Object.defineProperty(wrong, "url", { value: "https://other.ts.net/phone/api/v1/rpc" });
    await expect(pinnedFetch(origin, async () => wrong)("/phone/api/v1/rpc")).rejects.toThrow(/redirect/);
  });

  it("stores only validated device pairing and refuses another server at the saved address", async () => {
    expect(readPairing(JSON.stringify(device))).toEqual(device);
    expect(() => readPairing(JSON.stringify({ ...device, origin: "https://evil.org" }))).toThrow();
    expect(() => readPairing(JSON.stringify({ ...device, token: "partial" }))).toThrow();
    const request = vi.fn<typeof fetch>(async (_url, init) => {
      expect(new Headers(init?.headers).get("Origin")).toBe(origin);
      return response({ protocolVersion: 1, device: { id: device.deviceId, name: "Android" }, token: device.token, serverId: device.serverId });
    });
    await expect(pairDesktop(origin, "ABCDEFGHJKMN", "Android", request)).resolves.toEqual(device);
    const bootstrap = () => response({ protocolVersion: 1, device: { id: device.deviceId }, serverId: device.serverId });
    const connected = await connectDesktop(device, async () => bootstrap(), () => "native-id");
    expect(connected.gateway).toBeInstanceOf(Gateway);
    await expect(connectDesktop(device, async () => response({ protocolVersion: 1, device: { id: device.deviceId }, serverId: "another" }), () => "id")).rejects.toThrow(/no longer identifies/);
    await expect(connectDesktop(device, async () => response({ protocolVersion: 1, device: { id: "another" }, serverId: device.serverId }), () => "id")).rejects.toThrow(/no longer identifies/);
  });

  it("pins only the notification UUID resource and validates enrollment receipts", async () => {
    const id = "278fb3ae-81bf-4c36-bba5-ea9a46ade023", path = `/phone/api/v1/native-push-events/${id}`;
    expect(gatewayUrl(origin, path)).toBe(origin + path);
    for (const suffix of ["../rpc", "session", `${id}/extra`, `${id}?token=a`, `%32${id.slice(1)}`, `${id}#path`]) {
      expect(() => gatewayUrl(origin, `/phone/api/v1/native-push-events/${suffix}`)).toThrow();
    }
    const native = pinnedFetch(origin, vi.fn(async (input) => {
      expect(String(input).startsWith(origin + "/phone/api/v1/")).toBe(true);
      return response({ subscribed: true, registrationId: id });
    }));
    const params = { provider: "fcm" as const, projectId: "synchord-fixture", token: "fixture-registration-token", notifications: { approval: true, input: true, turnCompleted: true } };
    await expect(new Gateway(device.token, native).registerNativePush(params)).resolves.toEqual({ subscribed: true, registrationId: id });
    await expect(new Gateway(device.token, async () => response({ subscribed: true })).registerNativePush(params)).rejects.toThrow(/receipt/);
    await expect(new Gateway(device.token, async () => response({ subscribed: true })).unregisterNativePush()).rejects.toThrow(/removal receipt/);
    await expect(new Gateway(device.token, async () => response({ subscribed: false })).unregisterNativePush()).resolves.toEqual({ subscribed: false });
  });

  it("uses injected native UUIDs and retains a command identity across an uncertain network result", async () => {
    let generated = 0;
    const uuid = () => `native-${++generated}`;
    const request = vi.fn<typeof fetch>(async (_input, init) => {
      const rpc = JSON.parse(String(init?.body));
      return response({ jsonrpc: "2.0", id: rpc.id, result: rpc.id });
    });
    const gateway = new Gateway("token", request, uuid);
    await expect(gateway.rpc("session.inspect", {})).resolves.toBe("native-1");
    const command = new CommandId(uuid);
    const ids: Array<string | undefined> = [];
    const call = async <T,>(_method: string, _params: Record<string, unknown>, id?: string): Promise<T> => {
      ids.push(id);
      if (ids.length === 1) throw new TypeError("Network lost");
      return { accepted: true } as T;
    };
    await expect(command.run({ rpc: call }, "turn.start", { prompt: "short" })).rejects.toThrow();
    await command.run({ rpc: call }, "turn.start", { prompt: "short" });
    expect(ids).toEqual(["native-2", "native-2"]);
  });
});
