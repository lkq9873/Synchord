import { afterEach, describe, expect, it, vi } from "vitest";
import type { PhoneBootstrap, PhoneState } from "../phoneContract";
import { Gateway, GatewayError } from "../../../../packages/phone-client/gateway";
import { PhoneConnection } from "../../../../packages/phone-client/connection";

class Socket {
  readyState: number = WebSocket.CONNECTING;
  sent: string[] = [];
  onopen?: () => void;
  onmessage?: (event: { data: string }) => void;
  onclose?: (event: { code: number }) => void;
  send(data: string) { this.sent.push(data); }
  close(code = 1000) { this.readyState = WebSocket.CLOSED; this.onclose?.({ code }); }
  open() { this.readyState = WebSocket.OPEN; this.onopen?.(); }
  state(value: PhoneState) { this.onmessage?.({ data: JSON.stringify({ jsonrpc: "2.0", method: "phone.state", params: value }) }); }
}

const bootstrap: PhoneBootstrap = { protocolVersion: 1, serverId: "server", bootId: "boot", device: {
  id: "device", name: "Android", createdAtUnixMs: 0, lastSeenAtUnixMs: 0, pushSubscribed: false },
  features: ["sessions", "operations"], push: { available: false }, service: { connected: true, connectionId: "service" } };
function state(connectionId: string | null = "service"): PhoneState {
  return { revision: 1, service: { connected: !!connectionId, connectionId }, pending: [], tasks: [],
    workflows: { revision: 0, observing: false, runs: [] }, catalog: { projects: [], sessions: [{ sessionId: "session", title: "Conversation",
      workspaceRoot: "project", workspacePath: "/project", agent: "antigravity", agentVersion: "fixture", transport: "native", favorite: false,
      archived: false, createdAtUnixMs: 0, updatedAtUnixMs: 0, runtime: "ready", live: true, pending: { approvals: 0, inputs: 0 },
      actions: { start: { available: true }, steer: { available: false }, cancel: { available: false } } }] } };
}
const response = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status });
const clients: PhoneConnection[] = [];
afterEach(() => { for (const client of clients.splice(0)) client.dispose(); vi.useRealTimers(); });
const flush = () => vi.advanceTimersByTimeAsync(0);

function setup() {
  vi.useFakeTimers();
  const made: Socket[] = [], requests: Array<[string, string | undefined]> = [];
  let read: () => Promise<Response> = async () => response(bootstrap);
  let rpc: (method: string) => Promise<unknown> = async () => ({ turnId: "turn" });
  const request: typeof fetch = async (input, init) => {
    const path = String(input), method = path.endsWith("/rpc") ? JSON.parse(String(init?.body)).method as string : undefined;
    requests.push([path, method]);
    if (path.endsWith("/bootstrap")) return await read();
    if (path.endsWith("/ws-ticket")) return response({ ticket: "fixture", protocol: "synchord.phone.v1", expiresAtUnixMs: 0 });
    const frame = JSON.parse(String(init?.body));
    return response({ jsonrpc: "2.0", id: frame.id, result: await rpc(frame.method) });
  };
  const client = new PhoneConnection(new Gateway("fixture-only", request, () => "fixture-id"), {
    origin: "https://pc.test.ts.net", serverId: "server", deviceId: "device", requestId: () => "fixture-id",
    makeSocket: () => { const socket = new Socket(); made.push(socket); return socket as unknown as WebSocket; },
  });
  clients.push(client);
  return { client, made, requests, read: (value: typeof read) => { read = value; }, rpc: (value: typeof rpc) => { rpc = value; } };
}

async function open(f: ReturnType<typeof setup>) {
  f.client.setForeground(true); await flush();
  const socket = f.made.at(-1)!; socket.open(); socket.state(state()); await flush(); return socket;
}

describe("the paired phone connection owner", () => {
  it("binds result handles to the original connection, including late replies and subsequent pages", async () => {
    const f = setup(); const socket = await open(f); let complete!: (value: unknown) => void;
    f.rpc(() => new Promise((resolve) => { complete = resolve; }));
    const results = f.client.results("session"), reading = results.toolOutput("tool");
    const stale = expect(reading).rejects.toThrow(/connection changed/);
    socket.state({ ...state("replacement"), revision: 2 }); complete({ text: "old", nextOffset: 3, end: true });
    await flush(); await stale;
    const requests = f.requests.length;
    await expect(results.toolOutput("tool", 3)).rejects.toThrow(/connection changed/);
    expect(f.requests).toHaveLength(requests);
    f.rpc(async () => ({ text: "fresh", nextOffset: 5, end: true }));
    await expect(f.client.results("session").toolOutput("tool")).resolves.toEqual({ text: "fresh", nextOffset: 5, end: true });
    f.client.setForeground(false);
    expect(() => f.client.results("session")).toThrow(/verified/);
  });

  it("gates live state, history and actions until this connection's identity is confirmed", async () => {
    const f = setup(); let complete!: (value: Response) => void;
    f.read(() => new Promise((resolve) => { complete = resolve; }));
    const before = f.client.snapshot(); expect(f.client.snapshot()).toBe(before);
    const socket = await open(f);
    expect(f.client.snapshot().ready).toBe(false); expect(f.client.snapshot().state).toBeUndefined();
    expect(f.client.open).toBe(false);
    expect(() => f.client.actions.prepareStart("session", "Fixture")).toThrow(/fresh connection/);
    await expect(f.client.watch(["session"])).rejects.toThrow(/verified/);
    expect(socket.sent).toEqual([]);
    complete(response(bootstrap)); await flush();
    expect(f.client.snapshot()).toMatchObject({ status: "open", ready: true, state: { service: { connectionId: "service" } } });
    await expect(f.client.actions.prepareStart("session", "Fixture").run()).resolves.toEqual({ turnId: "turn" });
    await expect(f.client.rpc("turn.start", { sessionId: "session", prompt: "Bypass" })).rejects.toThrow(/typed phone action/);
    expect(f.requests.filter(([, method]) => method === "turn.start")).toHaveLength(1);
  });

  it("reads a conversation's allowance through the connection itself, as the usage sheet does", async () => {
    const f = setup(); await open(f); await flush();
    f.rpc(async (method) => method === "session.quota" ? { quota: { revision: 1, status: "ready", windows: [{ label: "Five hour", remainingPercent: 82 }], readAtMs: 5 } } : {});
    await expect(f.client.conversations.loadQuota("session")).resolves.toMatchObject({ windows: [{ remainingPercent: 82 }] });
    await expect(f.client.conversations.loadQuota("session", true)).resolves.toMatchObject({ windows: [{ remainingPercent: 82 }] });
    expect(f.requests.filter(([, method]) => method === "session.quota")).toHaveLength(2);
  });

  it.each(["desktop", "device", "protocol"])("blocks a %s mismatch without publishing that socket's state or re-pairing", async (kind) => {
    const f = setup();
    f.read(async () => response(kind === "desktop" ? { ...bootstrap, serverId: "other-server" }
      : kind === "device" ? { ...bootstrap, device: { ...bootstrap.device, id: "other-device" } } : { ...bootstrap, protocolVersion: 2 }));
    const socket = await open(f);
    expect(socket.readyState).toBe(WebSocket.CLOSED);
    expect(f.client.snapshot()).toMatchObject({ ready: false, status: kind === "protocol" ? "incompatible" : "stopped" });
    expect(f.client.snapshot().state).toBeUndefined();
    expect(() => f.client.actions.prepareStart("session", "Fixture")).toThrow();
    const count = f.requests.length; await vi.advanceTimersByTimeAsync(60_000); expect(f.requests).toHaveLength(count);
    // Explicit reconnect still checks the original server/device; no substitute pairing.
    f.client.reconnect(); await flush(); f.made.at(-1)!.open(); f.made.at(-1)!.state(state()); await flush();
    expect(f.client.snapshot().ready).toBe(false);
  });

  it("ignores an old identity/unauthorized result after background pause and verified resume", async () => {
    const f = setup(); let complete!: (value: Response) => void;
    f.read(() => new Promise((resolve) => { complete = resolve; }));
    await open(f);
    f.client.setForeground(false);
    f.read(async () => response(bootstrap));
    await open(f);
    expect(f.client.snapshot().ready).toBe(true);
    complete(response({ error: { code: "unauthorized", message: "Old request" } }, 401)); await flush();
    expect(f.client.snapshot()).toMatchObject({ status: "open", ready: true });
    expect(f.made.at(-1)!.readyState).toBe(WebSocket.OPEN);
  });

  it("does not reuse cached state or bootstrap stamps when a new socket opens", async () => {
    const f = setup(); const first = await open(f);
    expect(f.client.snapshot().ready).toBe(true);
    first.close(1006); await vi.advanceTimersByTimeAsync(1000);
    f.made.at(-1)!.open(); await flush();
    expect(f.client.snapshot().ready).toBe(false);
    expect(f.client.snapshot().state?.catalog?.sessions[0].sessionId).toBe("session"); // Display-only cache.
    expect(() => f.client.actions.prepareStart("session", "Fixture")).toThrow(/fresh connection/);
    f.made.at(-1)!.state(state()); await flush(); expect(f.client.open).toBe(true);
  });

  it("recovers a transient bootstrap failure with bounded retries and cancels retries in the background", async () => {
    const f = setup(); let calls = 0;
    f.read(async () => { if (++calls === 1) throw new TypeError("Offline"); return response(bootstrap); });
    await open(f);
    expect(f.client.snapshot()).toMatchObject({ ready: false, error: "Offline" });
    await vi.advanceTimersByTimeAsync(999); expect(calls).toBe(1);
    await vi.advanceTimersByTimeAsync(1); expect(f.client.snapshot()).toMatchObject({ ready: true, status: "open" });
    f.read(async () => { calls++; throw new TypeError("Offline"); });
    f.client.reconnect(); await flush(); f.made.at(-1)!.open(); f.made.at(-1)!.state(state()); await flush();
    f.client.setForeground(false); const paused = calls;
    await vi.advanceTimersByTimeAsync(60_000); expect(calls).toBe(paused);
  });

  it("invalidates an in-flight history response and watches when the service changes inside one socket", async () => {
    const f = setup(); const socket = await open(f); let complete!: (value: unknown) => void;
    f.rpc(() => new Promise((resolve) => { complete = resolve; }));
    const reading = f.client.rpc("session.inspect", { sessionId: "session" });
    const failed = expect(reading).rejects.toThrow(/connection changed/);
    const previous = f.client.generation;
    socket.state({ ...state("replacement"), revision: 2 });
    expect(f.client.generation).toBeGreaterThan(previous);
    complete({ snapshot: "old" }); await flush(); await failed;
    socket.state({ ...state(null), revision: 3 }); expect(f.client.open).toBe(false);
  });

  it("shares pending requests/dismissals with actions and keeps cached requests read-only while paused", async () => {
    const f = setup(); const socket = await open(f);
    const request = { sessionId: "session", turnId: "turn", approvalId: "raw", title: "Allow", options: [{ optionId: "allow", label: "Allow" }] };
    socket.onmessage?.({ data: JSON.stringify({ jsonrpc: "2.0", method: "approval.request", params: { requestId: "broker-id", request } }) });
    expect(f.client.snapshot().state!.pending[0].requestId).toBe("broker-id");
    const command = f.client.actions.prepareApproval("broker-id", { optionId: "allow" });
    socket.onmessage?.({ data: JSON.stringify({ jsonrpc: "2.0", method: "approval.dismiss", params: { requestId: "broker-id", reason: "answered" } }) });
    await expect(command.run()).rejects.toThrow(/no longer pending/);
    f.client.setForeground(false);
    expect(() => f.client.actions.prepareStart("session", "Fixture")).toThrow(/Return to the app/);
    expect(f.requests.some(([, method]) => method === "approval.respond")).toBe(false);
  });

  it("makes active HTTP revocation terminal and ignores unauthorized replies from older read scopes", async () => {
    const f = setup(); await open(f); let fail!: (cause: unknown) => void;
    f.rpc(() => new Promise((_resolve, reject) => { fail = reject; }));
    const old = f.client.rpc("session.inspect", { sessionId: "session" });
    const oldFailed = expect(old).rejects.toThrow("Old revoked response");
    f.client.setForeground(false); await open(f);
    fail(new GatewayError(401, "unauthorized", "Old revoked response")); await flush(); await oldFailed;
    expect(f.client.snapshot().status).toBe("open");
    f.rpc(async () => { throw new GatewayError(401, "unauthorized", "Revoked"); });
    await expect(f.client.rpc("session.inspect", { sessionId: "session" })).rejects.toThrow("Revoked");
    expect(f.client.snapshot()).toMatchObject({ status: "revoked", ready: false });
    const count = f.requests.length;
    f.client.reconnect(); f.client.setForeground(false); f.client.setForeground(true); await vi.advanceTimersByTimeAsync(60_000);
    expect(f.requests).toHaveLength(count);
  });

  it("pauses/resumes the same owner through effect replay, and disposes without scheduling a reconnect", async () => {
    const f = setup(); await open(f);
    const listener = vi.fn(); const unsubscribe = f.client.subscribe(listener);
    f.client.setForeground(false); await open(f);
    expect(f.made).toHaveLength(2); expect(f.client.open).toBe(true);
    unsubscribe(); const heard = listener.mock.calls.length;
    f.client.dispose(); f.client.setForeground(true); f.client.reconnect(); await vi.advanceTimersByTimeAsync(60_000);
    expect(f.made).toHaveLength(2); expect(listener).toHaveBeenCalledTimes(heard);
  });
});
