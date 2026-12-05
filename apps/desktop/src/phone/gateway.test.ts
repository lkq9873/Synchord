import { describe, expect, it, vi } from "vitest";

import { CommandId, Gateway, GatewayError, PhoneRpcError, RPC_ERRORS, groupPairingCode, memoryDeviceStore, normalizePairingCode, pairDevice, refusalIn } from "./gateway";

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

describe("the phone's calls to its computer", () => {
  it("reads a pairing code as the gateway compares it, and groups it for typing", () => {
    expect(normalizePairingCode(" abcd-efgh jkmn ")).toBe("ABCDEFGHJKMN");
    // Letters the code never uses, typed for the digits they look like.
    expect(normalizePairingCode("OIL0-1abc-defg")).toBe("01101ABCDEFG");
    expect(groupPairingCode("abcdefghjkmn")).toBe("ABCD-EFGH-JKMN");
    expect(groupPairingCode("abcde")).toBe("ABCD-E");
  });

  it("pairs with the code and a name, and says why a code was refused", async () => {
    const request = vi.fn(async () => json(201, { device: { id: "d1", name: "iPhone" }, token: "t", serverId: "s", protocolVersion: 1 }));
    const paired = await pairDevice("abcd-efgh-jkmn", " iPhone ", request);
    expect(paired.token).toBe("t");
    const [url, init] = request.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/phone/api/v1/pair");
    expect(JSON.parse(init.body as string)).toEqual({ code: "ABCDEFGHJKMN", name: "iPhone" });

    const refused = vi.fn(async () => json(401, { error: { code: "invalid_pairing_code", message: "Invalid code." } }));
    const error = await pairDevice("ABCDEFGHJKMN", "iPhone", refused).catch((cause) => cause);
    expect(error).toBeInstanceOf(GatewayError);
    expect(error.code).toBe("invalid_pairing_code");
    expect(error.unauthorized).toBe(false);
  });

  it("sends its token with every call, and keeps the computer's RPC errors", async () => {
    const request = vi.fn(async (_url: string, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}"));
      return body.method === "turn.start"
        ? json(200, { jsonrpc: "2.0", id: body.id, error: { code: -32601, message: "Method is not available on the phone." } })
        : json(200, { jsonrpc: "2.0", id: body.id, result: { turnId: "t1" } });
    });
    const gateway = new Gateway("token-1", request as unknown as typeof fetch);
    await expect(gateway.rpc("session.inspect", { sessionId: "s" })).resolves.toEqual({ turnId: "t1" });
    const init = request.mock.calls[0][1] as RequestInit;
    expect((init.headers as Record<string, string>).Authorization).toBe("Bearer token-1");
    const refused = await gateway.rpc("turn.start", { sessionId: "s", prompt: "Hi" }).catch((cause: PhoneRpcError) => cause) as PhoneRpcError;
    expect(refused).toBeInstanceOf(PhoneRpcError);
    expect(refused.code).toBe(-32601);

    const revoked = new Gateway("old", vi.fn(async () => json(401, { error: { code: "unauthorized", message: "No." } })) as unknown as typeof fetch);
    expect((await revoked.bootstrap().catch((cause) => cause)).unauthorized).toBe(true);
  });

  it("keeps a command's id until the computer answers it, so one tried again is not done twice", async () => {
    const ids: string[] = [];
    let answer: () => Promise<unknown> = async () => { throw new TypeError("Load failed"); };
    const gateway = { rpc: vi.fn(async (_method: string, _params: unknown, id?: string) => { ids.push(id!); return answer(); }) } as unknown as Gateway;
    const command = new CommandId();
    const send = (prompt: string) => command.run(gateway, "turn.start", { sessionId: "s", prompt }).catch((cause) => cause);

    // The computer was not reached, twice; then an HTTP refusal that did nothing.
    await send("Fix it");
    await send("Fix it");
    answer = async () => { throw new GatewayError(503, "service_unavailable", "Synchord's service is disconnected."); };
    await send("Fix it");
    expect(new Set(ids).size).toBe(1);
    expect(ids[0]).toMatch(/^[0-9a-f-]{36}$/);
    // Other words are another command.
    await send("Fix it properly");
    expect(ids[3]).not.toBe(ids[0]);
    // Answered, with a refusal or a result: said again, it is a new command.
    answer = async () => { throw new PhoneRpcError(-32041, "This conversation is not ready to start a turn."); };
    await send("Fix it properly");
    expect(ids[4]).toBe(ids[3]);
    answer = async () => ({ turnId: "t1" });
    await expect(send("Fix it properly")).resolves.toEqual({ turnId: "t1" });
    expect(ids[5]).not.toBe(ids[4]);
    await send("Fix it properly");
    expect(ids[6]).not.toBe(ids[5]);
  });

  it("keeps a pairing in its store until it is forgotten", async () => {
    const store = memoryDeviceStore();
    await store.save({ token: "t", deviceId: "d", name: "iPhone", serverId: "s" });
    expect((await store.load())?.token).toBe("t");
    await store.forget();
    expect(await store.load()).toBeUndefined();
  });
});

// What the desktop's gateway says when it refuses reaches the phone in the
// phone's language (serviceText.ts), not in the desktop's English.
it("puts a refusal in the phone's language, and an unknown outcome in its own words", () => {
  const refused = new PhoneRpcError(-32040, "Synchord's service is disconnected. Reconnect it on the desktop.");
  expect(refusalIn("zh-Hans", refused, "不知道结果")).toBe("Synchord 服务断开了。请在电脑上重新连接。");
  expect(refusalIn("en", refused, "Unknown")).toBe("Synchord's service is disconnected. Reconnect it on the desktop.");
  expect(refusalIn("ja", new PhoneRpcError(RPC_ERRORS.outcomeUnknown, "hidden"), "結果が分かりません")).toBe("結果が分かりません");
  expect(refusalIn("zh-Hans", new Error("Network lost"), "不知道结果")).toBe("Network lost");
});
