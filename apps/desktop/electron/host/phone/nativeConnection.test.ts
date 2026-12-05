import { randomUUID } from "node:crypto";
import { afterEach, describe, expect, it } from "vitest";
import { PhoneConnection } from "../../../../../packages/phone-client/connection";
import { Gateway } from "../../../../../packages/phone-client/gateway";
import { pinnedFetch } from "../../../../../packages/phone-client/nativeAuthority";
import type { SessionEvent } from "../../../src/generated/SessionEvent";
import { SessionFeed, type FeedState } from "../../../src/phone/feed";
import { loopbackTransport } from "./testNativeClient";
import { gatewayFixture, ORIGIN } from "./testOperations";

const closers: Array<() => void | Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0).reverse()) await close(); });

/** Actual gateway frames; only the TLS transport and Agent service are fixtures. */
async function client() {
  const fixture = await gatewayFixture(); closers.push(fixture.close);
  const transport = loopbackTransport(fixture.port);
  const requests: Array<{ path: string; method?: string; id?: string }> = [];
  let lost: string | undefined;
  const gateway = new Gateway(fixture.token, pinnedFetch(ORIGIN, async (url, init) => {
    const path = new URL(String(url)).pathname;
    const frame = path.endsWith("/rpc") ? JSON.parse(String(init?.body)) : undefined;
    requests.push({ path, method: frame?.method, id: frame?.id });
    const response = await transport(url, init);
    if (lost && frame?.method === lost) { lost = undefined; throw new TypeError("Response lost after desktop acceptance"); }
    return response;
  }), randomUUID);
  let sockets = 0;
  const connection = new PhoneConnection(gateway, { origin: ORIGIN, serverId: fixture.serverId, deviceId: fixture.device.id,
    requestId: randomUUID, makeSocket: (url, protocols) => {
      expect(new URL(url).origin).toBe(ORIGIN.replace("https:", "wss:")); sockets++;
      return new WebSocket(`ws://127.0.0.1:${fixture.port}${new URL(url).pathname}`, { protocols, headers: { Origin: ORIGIN } } as unknown as string[]);
    } });
  closers.push(() => connection.dispose());
  connection.setForeground(true);
  await expect.poll(() => connection.open).toBe(true);
  await expect.poll(() => connection.snapshot().state?.catalog?.sessions.length).toBe(1);
  return { fixture, connection, requests, sockets: () => sockets, lose: (method: string) => { lost = method; } };
}

function conversation(connection: PhoneConnection) {
  let state: FeedState = { loading: true, events: [] };
  const feed = new SessionFeed(connection, "session", (value) => { state = value; });
  const events = connection.subscribeEvents((event) => feed.receive(event));
  const changes = connection.subscribe(() => { if (connection.open) void feed.sync(); else feed.disconnected(); });
  closers.push(() => { events(); changes(); feed.stop(); });
  void feed.sync();
  return () => state;
}

describe("the managed native connection through the desktop gateway", () => {
  it("explicitly retries one uncertain intent after foreground resume without sending a second effect", async () => {
    const f = await client(); f.lose("turn.start");
    const command = f.connection.actions.prepareStart("session", "Fixture only");
    await expect(command.run()).rejects.toThrow(/Response lost/);
    await expect.poll(() => f.connection.snapshot().state?.catalog?.sessions[0].activeTurnId).toBe("turn");
    f.connection.setForeground(false);
    await expect(command.run()).rejects.toThrow(/Return to the app/);
    f.connection.setForeground(true);
    await expect.poll(() => f.connection.open).toBe(true);
    await expect(command.run()).resolves.toEqual({ turnId: "turn" });
    expect(f.sockets()).toBe(2);
    const starts = f.requests.filter((request) => request.method === "turn.start");
    expect(starts).toHaveLength(2); expect(starts[1].id).toBe(starts[0].id);
    expect(f.requests.filter((request) => request.path.endsWith("/bootstrap"))).toHaveLength(2);
    expect(f.fixture.service.sent.filter((frame) => frame.method === "turn.start")).toHaveLength(1);
  });

  it("re-watches and catches up recorded/live history after an Agent service change in the same socket", async () => {
    const f = await client();
    const history: SessionEvent[] = [{ sessionId: "session", seq: 1, turnId: "turn", event: { type: "agent_message_chunk", text: "First" } }];
    f.fixture.service.sessions[0].seq = 1;
    f.fixture.service.override((method, params) => method === "session.events" ? {
      events: history.filter((event) => event.seq > params.afterSeq), hasMore: false, snapshotSeq: history.length, compactedPrefixOmitted: false,
    } : undefined);
    const read = conversation(f.connection);
    await expect.poll(() => read().events.map((event) => event.seq)).toEqual([1]);
    const generation = f.connection.generation;
    await f.fixture.service.bridge.disconnect();
    await expect.poll(() => f.connection.open).toBe(false);
    history.push({ sessionId: "session", seq: 2, turnId: "turn", event: { type: "agent_message_chunk", text: "Missed" } });
    f.fixture.service.sessions[0].seq = 2;
    await f.fixture.service.bridge.connect(undefined, "fixture-only");
    await expect.poll(() => read().events.map((event) => event.seq)).toEqual([1, 2]);
    expect(f.connection.generation).toBeGreaterThan(generation);
    expect(f.sockets()).toBe(1);
    expect(f.requests.filter((request) => request.path.endsWith("/bootstrap"))).toHaveLength(1);
    expect(f.fixture.service.sent.filter((frame) => frame.method === "session.events").map((frame) => frame.params.afterSeq)).toEqual([0, 1]);
    let heard = 0;
    const unsubscribe = f.connection.subscribeEvents(() => heard++); closers.push(unsubscribe);
    const live: SessionEvent = { sessionId: "session", seq: 3, turnId: "turn", event: { type: "agent_message_chunk", text: "Live" } };
    f.fixture.service.emit({ jsonrpc: "2.0", method: "session.event", params: { event: live } });
    await expect.poll(() => read().events.map((event) => event.seq)).toEqual([1, 2, 3]);
    f.fixture.service.emit({ jsonrpc: "2.0", method: "session.event", params: { event: live } });
    await expect.poll(() => heard).toBe(2);
    expect(read().events.map((event) => event.seq)).toEqual([1, 2, 3]);
    expect(read().error).toBeUndefined();
  });

  it("stops permanently after desktop revocation without re-pairing on resume or explicit reconnect", async () => {
    const f = await client();
    await f.fixture.gateway.revokeDevice(f.fixture.device.id);
    await expect.poll(() => f.connection.snapshot().status).toBe("revoked");
    const count = f.requests.length;
    f.connection.setForeground(false); f.connection.setForeground(true); f.connection.reconnect();
    await expect(f.connection.rpc("session.inspect", { sessionId: "session" })).rejects.toThrow(/verified/);
    expect(() => f.connection.actions.prepareStart("session", "Do not send")).toThrow();
    expect(f.connection.snapshot().ready).toBe(false);
    expect(f.requests).toHaveLength(count); expect(f.sockets()).toBe(1);
    expect(f.requests.some((request) => request.path.endsWith("/pair"))).toBe(false);
  });
});
