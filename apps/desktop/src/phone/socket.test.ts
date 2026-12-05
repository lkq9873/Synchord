import { afterEach, describe, expect, it, vi } from "vitest";

import { Gateway, GatewayError } from "./gateway";
import { PhoneSocket, type SocketHandlers, type SocketStatus } from "./socket";

/** A WebSocket the test drives: what was sent, and what the server says. */
class FakeSocket {
  static last?: FakeSocket;
  readyState: number = WebSocket.CONNECTING;
  sent: string[] = [];
  onopen?: () => void;
  onmessage?: (message: { data: string }) => void;
  onclose?: (close: { code: number }) => void;
  constructor(readonly url: string, readonly protocols: string[]) { FakeSocket.last = this; }
  send(data: string) { this.sent.push(data); }
  close(code = 1000) { this.readyState = WebSocket.CLOSED; this.onclose?.({ code }); }
  opened() { this.readyState = WebSocket.OPEN; this.onopen?.(); }
  says(message: unknown) { this.onmessage?.({ data: JSON.stringify(message) }); }
  drops(code: number) { this.readyState = WebSocket.CLOSED; this.onclose?.({ code }); }
}

function setup(ticket: () => Promise<unknown> = async () => ({ ticket: "T1", expiresAtUnixMs: 0, protocol: "synchord.phone.v1" })) {
  const statuses: SocketStatus[] = [];
  const handlers = { status: (status: SocketStatus) => statuses.push(status), state: vi.fn(), event: vi.fn(), request: vi.fn(), dismiss: vi.fn() } satisfies SocketHandlers;
  const gateway = { socketTicket: ticket } as unknown as Gateway;
  const socket = new PhoneSocket(gateway, handlers, (url, protocols) => new FakeSocket(url, protocols) as unknown as WebSocket, "https://pc.tail.ts.net");
  return { socket, handlers, statuses };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
afterEach(() => { vi.useRealTimers(); FakeSocket.last = undefined; });

describe("the phone's live connection", () => {
  it("discards a ticket received from before background stop and resume", async () => {
    let complete: (value: unknown) => void = () => undefined;
    let calls = 0;
    const { socket } = setup(async () => {
      calls += 1;
      if (calls === 1) return await new Promise((resolve) => { complete = resolve; });
      return { protocol: "synchord.phone.v1", ticket: "new-ticket" };
    });
    socket.start();
    socket.stop();
    socket.start();
    await flush();
    const current = FakeSocket.last;
    expect(current?.protocols).toContain("auth.new-ticket");
    complete({ protocol: "synchord.phone.v1", ticket: "stale-ticket" });
    await flush();
    expect(FakeSocket.last).toBe(current);
    socket.stop();
  });

  it("opens with a one-use ticket as its protocol, and hands on what the computer says", async () => {
    const { socket, handlers, statuses } = setup();
    socket.start();
    await flush();
    const fake = FakeSocket.last!;
    expect(fake.url).toBe("wss://pc.tail.ts.net/phone/api/v1/ws");
    expect(fake.protocols).toEqual(["synchord.phone.v1", "auth.T1"]);
    fake.opened();
    expect(statuses).toEqual(["connecting", "open"]);
    fake.says({ jsonrpc: "2.0", method: "phone.state", params: { revision: 1, pending: [] } });
    fake.says({ jsonrpc: "2.0", method: "session.event", params: { event: { sessionId: "s", seq: 1 } } });
    fake.says({ jsonrpc: "2.0", method: "approval.request", params: { requestId: "r1", request: { sessionId: "s" } } });
    fake.says({ jsonrpc: "2.0", method: "input.dismiss", params: { requestId: "r2", inputId: "i", reason: "answered" } });
    expect(handlers.state).toHaveBeenCalledWith({ revision: 1, pending: [] });
    expect(handlers.event).toHaveBeenCalledWith({ sessionId: "s", seq: 1 });
    expect(handlers.request).toHaveBeenCalledWith({ kind: "approval", requestId: "r1", request: { sessionId: "s" } });
    expect(handlers.dismiss).toHaveBeenCalledWith("r2", "answered");

    // A watch is a request on the socket, answered by its id.
    const watching = socket.watch(["s"]);
    const sent = JSON.parse(fake.sent[0]);
    expect(sent).toMatchObject({ jsonrpc: "2.0", method: "phone.watch", params: { sessionIds: ["s"] } });
    fake.says({ jsonrpc: "2.0", id: sent.id, result: { sessionIds: ["s"], heads: { s: 7 } } });
    await expect(watching).resolves.toEqual({ sessionIds: ["s"], heads: { s: 7 } });
  });

  it("stops when the phone is revoked, and reconnects after any other drop", async () => {
    vi.useFakeTimers();
    const { socket, statuses } = setup();
    socket.start();
    await vi.advanceTimersByTimeAsync(0);
    const first = FakeSocket.last!;
    first.opened();
    const generation = socket.generation;
    first.drops(1006);
    expect(statuses.at(-1)).toBe("reconnecting");
    await vi.advanceTimersByTimeAsync(1000);
    const second = FakeSocket.last!;
    expect(second).not.toBe(first);
    second.opened();
    expect(socket.generation).toBe(generation + 1);
    second.drops(4403);
    expect(statuses.at(-1)).toBe("revoked");
    await vi.advanceTimersByTimeAsync(60_000);
    expect(FakeSocket.last).toBe(second);
  });

  it("keeps the newest state of a connection, and takes a new connection's first as it comes", async () => {
    vi.useFakeTimers();
    const { socket, handlers } = setup();
    socket.start();
    await vi.advanceTimersByTimeAsync(0);
    const first = FakeSocket.last!;
    first.opened();
    const state = (revision: number) => ({ jsonrpc: "2.0", method: "phone.state", params: { revision, pending: [] } });
    first.says(state(41));
    first.says(state(40));
    first.says(state(42));
    expect(handlers.state.mock.calls.map(([heard]) => heard.revision)).toEqual([41, 42]);
    // The computer's Synchord restarted: it counts from the start again.
    first.drops(1006);
    await vi.advanceTimersByTimeAsync(1000);
    const second = FakeSocket.last!;
    second.opened();
    second.says(state(1));
    expect(handlers.state.mock.calls.map(([heard]) => heard.revision)).toEqual([41, 42, 1]);
  });

  it("replaces a connection the phone slept through when it does not answer", async () => {
    vi.useFakeTimers();
    const { socket } = setup();
    socket.start();
    await vi.advanceTimersByTimeAsync(0);
    const first = FakeSocket.last!;
    first.opened();
    // Awake and answered: kept. The gateway takes a ping only with a nonce.
    socket.wake();
    const ping = JSON.parse(first.sent.at(-1)!);
    expect(ping.method).toBe("phone.ping");
    expect(ping.params.nonce).toMatch(/\S/);
    first.says({ jsonrpc: "2.0", id: ping.id, result: { pong: ping.params.nonce } });
    await vi.advanceTimersByTimeAsync(5000);
    expect(FakeSocket.last).toBe(first);
    // Refused is answered too: the connection is there.
    socket.wake();
    const refused = JSON.parse(first.sent.at(-1)!);
    first.says({ jsonrpc: "2.0", id: refused.id, error: { code: -32041, message: "Service connection changed. Send a fresh request." } });
    await vi.advanceTimersByTimeAsync(5000);
    expect(FakeSocket.last).toBe(first);
    // Silent: closed, and a new one opened at once.
    socket.wake();
    await vi.advanceTimersByTimeAsync(4000);
    expect(first.readyState).toBe(WebSocket.CLOSED);
    expect(FakeSocket.last).not.toBe(first);
  });

  it("takes a refused ticket for a revoked phone", async () => {
    const { socket, statuses } = setup(async () => { throw new GatewayError(401, "unauthorized", "Unauthorized"); });
    socket.start();
    await flush();
    expect(statuses).toEqual(["connecting", "revoked"]);
    expect(FakeSocket.last).toBeUndefined();
  });
});
